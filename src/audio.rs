use crate::probe::hidden_command;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

pub const MIN_SPEED: f64 = 0.5;
pub const MAX_SPEED: f64 = 4.0;
pub const EQ_MIN_DB: f32 = -12.0;
pub const EQ_MAX_DB: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqBands {
    pub bass_db: f32,
    pub mid_db: f32,
    pub treble_db: f32,
}

impl Default for EqBands {
    fn default() -> Self {
        Self {
            bass_db: 0.0,
            mid_db: 0.0,
            treble_db: 0.0,
        }
    }
}

impl EqBands {
    pub fn clamped(self) -> Self {
        Self {
            bass_db: self.bass_db.clamp(EQ_MIN_DB, EQ_MAX_DB),
            mid_db: self.mid_db.clamp(EQ_MIN_DB, EQ_MAX_DB),
            treble_db: self.treble_db.clamp(EQ_MIN_DB, EQ_MAX_DB),
        }
    }

    pub fn is_flat(&self) -> bool {
        self.bass_db.abs() < 0.05 && self.mid_db.abs() < 0.05 && self.treble_db.abs() < 0.05
    }
}

pub fn atempo_filter_chain(speed: f64) -> Option<String> {
    let mut s = speed.clamp(MIN_SPEED, MAX_SPEED);
    if (s - 1.0).abs() < 1e-4 {
        return None;
    }
    let mut filters = Vec::new();
    while s > 2.0 + 1e-4 {
        filters.push("atempo=2.0".to_string());
        s /= 2.0;
    }
    while s < 0.5 - 1e-4 {
        filters.push("atempo=0.5".to_string());
        s /= 0.5;
    }
    filters.push(format!("atempo={s:.4}"));
    Some(filters.join(","))
}

#[derive(Clone, Copy)]
struct BiquadCoeffs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl BiquadCoeffs {
    const IDENTITY: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    fn from_raw(b0: f32, b1: f32, b2: f32, a0: f32, a1: f32, a2: f32) -> Self {
        if a0.abs() < 1e-12 {
            return Self::IDENTITY;
        }
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }

    fn low_shelf(sample_rate: f32, freq_hz: f32, gain_db: f32) -> Self {
        if gain_db.abs() < 0.05 || sample_rate <= 0.0 {
            return Self::IDENTITY;
        }
        let a = 10.0_f32.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f32::consts::PI * freq_hz.min(sample_rate * 0.45) / sample_rate;
        let (s, c) = w0.sin_cos();
        let two_sqrt_a_alpha = s * (2.0 * a).sqrt();
        Self::from_raw(
            a * ((a + 1.0) - (a - 1.0) * c + two_sqrt_a_alpha),
            2.0 * a * ((a - 1.0) - (a + 1.0) * c),
            a * ((a + 1.0) - (a - 1.0) * c - two_sqrt_a_alpha),
            (a + 1.0) + (a - 1.0) * c + two_sqrt_a_alpha,
            -2.0 * ((a - 1.0) + (a + 1.0) * c),
            (a + 1.0) + (a - 1.0) * c - two_sqrt_a_alpha,
        )
    }

    fn peaking(sample_rate: f32, freq_hz: f32, q: f32, gain_db: f32) -> Self {
        if gain_db.abs() < 0.05 || sample_rate <= 0.0 {
            return Self::IDENTITY;
        }
        let a = 10.0_f32.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f32::consts::PI * freq_hz.min(sample_rate * 0.45) / sample_rate;
        let (s, c) = w0.sin_cos();
        let alpha = s / (2.0 * q);
        Self::from_raw(
            1.0 + alpha * a,
            -2.0 * c,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * c,
            1.0 - alpha / a,
        )
    }

    fn high_shelf(sample_rate: f32, freq_hz: f32, gain_db: f32) -> Self {
        if gain_db.abs() < 0.05 || sample_rate <= 0.0 {
            return Self::IDENTITY;
        }
        let a = 10.0_f32.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f32::consts::PI * freq_hz.min(sample_rate * 0.45) / sample_rate;
        let (s, c) = w0.sin_cos();
        let two_sqrt_a_alpha = s * (2.0 * a).sqrt();
        Self::from_raw(
            a * ((a + 1.0) + (a - 1.0) * c + two_sqrt_a_alpha),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
            a * ((a + 1.0) + (a - 1.0) * c - two_sqrt_a_alpha),
            (a + 1.0) - (a - 1.0) * c + two_sqrt_a_alpha,
            2.0 * ((a - 1.0) - (a + 1.0) * c),
            (a + 1.0) - (a - 1.0) * c - two_sqrt_a_alpha,
        )
    }
}

#[derive(Default, Clone, Copy)]
struct BiquadState {
    z1: f32,
    z2: f32,
}

impl BiquadState {
    #[inline]
    fn process(&mut self, x: f32, c: &BiquadCoeffs) -> f32 {
        let y = c.b0 * x + self.z1;
        self.z1 = c.b1 * x - c.a1 * y + self.z2;
        self.z2 = c.b2 * x - c.a2 * y;
        y
    }
}

struct ThreeBandEq {
    sample_rate: f32,
    bands: EqBands,
    bass: BiquadCoeffs,
    mid: BiquadCoeffs,
    treble: BiquadCoeffs,
    states: Vec<[BiquadState; 3]>,
}

impl ThreeBandEq {
    fn new(sample_rate: f32, channels: usize) -> Self {
        Self {
            sample_rate,
            bands: EqBands::default(),
            bass: BiquadCoeffs::IDENTITY,
            mid: BiquadCoeffs::IDENTITY,
            treble: BiquadCoeffs::IDENTITY,
            states: vec![[BiquadState::default(); 3]; channels.max(1)],
        }
    }

    fn update(&mut self, bands: EqBands) {
        if bands == self.bands {
            return;
        }
        self.bands = bands;
        self.bass = BiquadCoeffs::low_shelf(self.sample_rate, 120.0, bands.bass_db);
        self.mid = BiquadCoeffs::peaking(self.sample_rate, 1000.0, 0.707, bands.mid_db);
        self.treble = BiquadCoeffs::high_shelf(self.sample_rate, 6000.0, bands.treble_db);
    }

    fn reset(&mut self) {
        for ch in &mut self.states {
            *ch = [BiquadState::default(); 3];
        }
    }

    #[inline]
    fn process(&mut self, ch: usize, x: f32) -> f32 {
        if self.bands.is_flat() {
            return x;
        }
        let idx = ch % self.states.len();
        let st = &mut self.states[idx];
        let y = st[0].process(x, &self.bass);
        let y = st[1].process(y, &self.mid);
        st[2].process(y, &self.treble)
    }
}

struct SharedAudio {
    buffer: Mutex<VecDeque<f32>>,
    space_cv: Condvar,
    max_samples: usize,
    playing: AtomicBool,
    muted: AtomicBool,
    volume_bits: AtomicU32,
    eq_bass_bits: AtomicU32,
    eq_mid_bits: AtomicU32,
    eq_treble_bits: AtomicU32,
    samples_played: AtomicU64,
    level_bits: AtomicU32,
    bass_bits: AtomicU32,
    eof: AtomicBool,
}

impl SharedAudio {
    fn new(sample_rate: u32, channels: u16) -> Self {
        // ~0.5 secondi di buffer PCM per assorbire jitter senza latenza eccessiva
        let max_samples = (sample_rate as usize * channels as usize / 2).max(4096);
        Self {
            buffer: Mutex::new(VecDeque::with_capacity(max_samples)),
            space_cv: Condvar::new(),
            max_samples,
            playing: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            volume_bits: AtomicU32::new(1.0_f32.to_bits()),
            eq_bass_bits: AtomicU32::new(0.0_f32.to_bits()),
            eq_mid_bits: AtomicU32::new(0.0_f32.to_bits()),
            eq_treble_bits: AtomicU32::new(0.0_f32.to_bits()),
            samples_played: AtomicU64::new(0),
            level_bits: AtomicU32::new(0.0_f32.to_bits()),
            bass_bits: AtomicU32::new(0.0_f32.to_bits()),
            eof: AtomicBool::new(false),
        }
    }

    fn effective_volume(&self) -> f32 {
        if self.muted.load(Ordering::Relaxed) {
            0.0
        } else {
            f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
        }
    }

    fn eq_bands(&self) -> EqBands {
        EqBands {
            bass_db: f32::from_bits(self.eq_bass_bits.load(Ordering::Relaxed)),
            mid_db: f32::from_bits(self.eq_mid_bits.load(Ordering::Relaxed)),
            treble_db: f32::from_bits(self.eq_treble_bits.load(Ordering::Relaxed)),
        }
    }
}

pub struct AudioEngine {
    _stream: cpal::Stream,
    sample_rate: u32,
    channels: u16,
    shared: Arc<SharedAudio>,
    start_secs: f64,
    speed: f64,
    stop_flag: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    reader_thread: Option<JoinHandle<()>>,
}

impl AudioEngine {
    pub fn new() -> Result<Self, String> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| "No audio output device found.".to_string())?;
        let default_config = device
            .default_output_config()
            .map_err(|e| format!("Audio configuration error: {e}"))?;

        let sample_rate = default_config.sample_rate().0;
        let channels = default_config.channels();
        let sample_format = default_config.sample_format();
        let stream_config: cpal::StreamConfig = default_config.into();

        let shared = Arc::new(SharedAudio::new(sample_rate, channels));
        let stream = match sample_format {
            cpal::SampleFormat::F32 => build_output_stream::<f32>(&device, &stream_config, &shared)?,
            cpal::SampleFormat::I16 => build_output_stream::<i16>(&device, &stream_config, &shared)?,
            cpal::SampleFormat::U16 => build_output_stream::<u16>(&device, &stream_config, &shared)?,
            other => {
                return Err(format!(
                    "Unsupported audio output format: {other:?}"
                ));
            }
        };

        stream
            .play()
            .map_err(|e| format!("Failed to start audio stream: {e}"))?;

        Ok(Self {
            _stream: stream,
            sample_rate,
            channels,
            shared,
            start_secs: 0.0,
            speed: 1.0,
            stop_flag: Arc::new(AtomicBool::new(false)),
            child: Arc::new(Mutex::new(None)),
            reader_thread: None,
        })
    }

    pub fn start(&mut self, path: &Path, start_secs: f64, speed: f64) -> Result<(), String> {
        self.stop();

        self.start_secs = start_secs.max(0.0);
        self.speed = speed.clamp(MIN_SPEED, MAX_SPEED);
        self.shared.samples_played.store(0, Ordering::Relaxed);
        self.shared.level_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
        self.shared.bass_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
        self.shared.eof.store(false, Ordering::Relaxed);
        self.shared.buffer.lock().unwrap().clear();

        let stop_flag = Arc::new(AtomicBool::new(false));
        let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

        let mut cmd = hidden_command("ffmpeg");
        cmd.args(["-hide_banner", "-loglevel", "error"]);
        if self.start_secs > 0.001 {
            cmd.args(["-ss", &format!("{:.3}", self.start_secs)]);
        }
        cmd.arg("-i")
            .arg(path)
            .args(["-map", "0:a:0", "-vn", "-sn", "-dn"]);
        if let Some(af) = atempo_filter_chain(self.speed) {
            cmd.args(["-af", &af]);
        }
        cmd.args([
                "-ac",
                &self.channels.to_string(),
                "-ar",
                &self.sample_rate.to_string(),
                "-f",
                "f32le",
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to launch ffmpeg audio: {e}"))?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| "ffmpeg audio stdout pipe unavailable.".to_string())?;

        *child_slot.lock().unwrap() = Some(child);

        let shared_clone = Arc::clone(&self.shared);
        let stop_clone = Arc::clone(&stop_flag);
        let child_clone = Arc::clone(&child_slot);

        let handle = thread::spawn(move || {
            let mut raw = vec![0u8; 16_384];
            let mut leftover: Vec<u8> = Vec::with_capacity(4);

            while !stop_clone.load(Ordering::Relaxed) {
                match stdout.read(&mut raw) {
                    Ok(0) => break,
                    Ok(n) => {
                        let mut offset = 0;
                        let mut samples = Vec::with_capacity((n + leftover.len()) / 4);

                        if !leftover.is_empty() {
                            while leftover.len() < 4 && offset < n {
                                leftover.push(raw[offset]);
                                offset += 1;
                            }
                            if leftover.len() == 4 {
                                let b = [leftover[0], leftover[1], leftover[2], leftover[3]];
                                samples.push(f32::from_le_bytes(b));
                                leftover.clear();
                            }
                        }

                        let chunks = raw[offset..n].chunks_exact(4);
                        let rem = chunks.remainder();
                        for chunk in chunks {
                            samples.push(f32::from_le_bytes([
                                chunk[0], chunk[1], chunk[2], chunk[3],
                            ]));
                        }
                        leftover.extend_from_slice(rem);

                        // Push con backpressure su Condvar (0 wake-up in pausa)
                        let mut idx = 0;
                        let mut buf = shared_clone.buffer.lock().unwrap();
                        while idx < samples.len() && !stop_clone.load(Ordering::Acquire) {
                            let free = shared_clone.max_samples.saturating_sub(buf.len());
                            if free > 0 {
                                let take = free.min(samples.len() - idx);
                                buf.extend(&samples[idx..idx + take]);
                                idx += take;
                            } else {
                                buf = shared_clone.space_cv.wait(buf).unwrap();
                            }
                        }
                    }
                    Err(_) => break,
                }
            }

            shared_clone.eof.store(true, Ordering::Relaxed);
            if let Some(mut c) = child_clone.lock().unwrap().take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        });

        self.stop_flag = stop_flag;
        self.child = child_slot;
        self.reader_thread = Some(handle);
        Ok(())
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        self.shared.playing.store(false, Ordering::Relaxed);
        {
            let _guard = self.shared.buffer.lock().unwrap();
            self.shared.space_cv.notify_all();
        }
        if let Some(mut c) = self.child.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(handle) = self.reader_thread.take() {
            let _ = handle.join();
        }
        self.shared.buffer.lock().unwrap().clear();
    }

    pub fn set_playing(&self, playing: bool) {
        self.shared.playing.store(playing, Ordering::Relaxed);
    }

    pub fn set_volume(&self, volume: f32) {
        self.shared
            .volume_bits
            .store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
    }

    pub fn set_eq(&self, bands: EqBands) {
        let b = bands.clamped();
        self.shared
            .eq_bass_bits
            .store(b.bass_db.to_bits(), Ordering::Relaxed);
        self.shared
            .eq_mid_bits
            .store(b.mid_db.to_bits(), Ordering::Relaxed);
        self.shared
            .eq_treble_bits
            .store(b.treble_db.to_bits(), Ordering::Relaxed);
    }

    pub fn playback_secs(&self) -> f64 {
        let samples = self.shared.samples_played.load(Ordering::Relaxed);
        let frames = samples as f64 / self.channels as f64;
        self.start_secs + (frames / self.sample_rate as f64) * self.speed
    }

    pub fn is_finished(&self) -> bool {
        self.shared.eof.load(Ordering::Relaxed) && self.shared.buffer.lock().unwrap().is_empty()
    }

    /// Livelli audio in tempo reale `(rms_globale, bassi)` normalizzati in `0.0..=1.0`.
    pub fn audio_levels(&self) -> (f32, f32) {
        if !self.shared.playing.load(Ordering::Relaxed)
            || self.shared.muted.load(Ordering::Relaxed)
        {
            return (0.0, 0.0);
        }
        let level = f32::from_bits(self.shared.level_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0);
        let bass = f32::from_bits(self.shared.bass_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0);
        (level, bass)
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

fn build_output_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    shared: &Arc<SharedAudio>,
) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let shared = Arc::clone(shared);
    let channels = config.channels.max(1) as usize;
    let sample_rate = config.sample_rate.0.max(1) as f32;
    let lp_alpha = (1.0 - (-2.0 * std::f32::consts::PI * 160.0 / sample_rate).exp())
        .clamp(0.001, 0.25);
    let mut lp_state = 0.0_f32;
    let mut eq = ThreeBandEq::new(sample_rate, channels);
    let mut was_playing = false;
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _| {
                if !shared.playing.load(Ordering::Relaxed) {
                    if was_playing {
                        eq.reset();
                        was_playing = false;
                    }
                    for out in data.iter_mut() {
                        *out = T::from_sample(0.0);
                    }
                    shared.level_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
                    shared.bass_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
                    return;
                }
                was_playing = true;

                eq.update(shared.eq_bands());
                let vol = shared.effective_volume();
                let mut buf = shared.buffer.lock().unwrap();
                let mut consumed = 0u64;
                let mut sum_sq = 0.0_f32;
                let mut bass_sq = 0.0_f32;
                let mut frame_acc = 0.0_f32;
                let mut frame_ch = 0usize;
                let mut frames = 0usize;

                for out in data.iter_mut() {
                    if let Some(raw_s) = buf.pop_front() {
                        let s = eq.process(frame_ch, raw_s);
                        let out_s = (s * vol).clamp(-1.0, 1.0);
                        *out = T::from_sample(out_s);
                        consumed += 1;
                        // Analizza il segnale pre-volume così i visual restano reattivi anche a volume basso
                        sum_sq += s * s;
                        frame_acc += s;
                        frame_ch += 1;
                        if frame_ch == channels {
                            let mono = frame_acc / channels as f32;
                            lp_state += lp_alpha * (mono - lp_state);
                            bass_sq += lp_state * lp_state;
                            frame_acc = 0.0;
                            frame_ch = 0;
                            frames += 1;
                        }
                    } else {
                        *out = T::from_sample(0.0);
                    }
                }

                drop(buf);

                if consumed > 0 {
                    shared.space_cv.notify_one();
                    shared.samples_played.fetch_add(consumed, Ordering::Relaxed);
                    let rms = (sum_sq / consumed as f32).sqrt();
                    let level = (rms * 5.2).clamp(0.0, 1.0).powf(0.72);
                    let bass = if frames > 0 {
                        ((bass_sq / frames as f32).sqrt() * 7.2)
                            .clamp(0.0, 1.0)
                            .powf(0.72)
                    } else {
                        0.0
                    };
                    shared.level_bits.store(level.to_bits(), Ordering::Relaxed);
                    shared.bass_bits.store(bass.to_bits(), Ordering::Relaxed);
                } else {
                    shared.level_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
                    shared.bass_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
                }
            },
            |_err| {},
            None,
        )
        .map_err(|e| format!("Failed to create audio stream: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_atempo_filter_chains() {
        assert_eq!(atempo_filter_chain(1.0), None);
        assert_eq!(atempo_filter_chain(0.5).as_deref(), Some("atempo=0.5000"));
        assert_eq!(atempo_filter_chain(1.5).as_deref(), Some("atempo=1.5000"));
        assert_eq!(atempo_filter_chain(2.0).as_deref(), Some("atempo=2.0000"));
        assert_eq!(
            atempo_filter_chain(3.0).as_deref(),
            Some("atempo=2.0,atempo=1.5000")
        );
        assert_eq!(
            atempo_filter_chain(4.0).as_deref(),
            Some("atempo=2.0,atempo=2.0000")
        );
    }

    #[test]
    fn eq_flat_is_passthrough_and_boosts_target_band() {
        let sr = 48_000.0;
        let mut eq = ThreeBandEq::new(sr, 2);
        assert_eq!(eq.process(0, 0.42), 0.42);

        let measure_rms = |eq: &mut ThreeBandEq, freq: f32| -> f32 {
            eq.reset();
            let mut sum_sq = 0.0_f32;
            let n = 4096;
            for i in 0..n {
                let x = (2.0 * std::f32::consts::PI * freq * i as f32 / sr).sin() * 0.25;
                let y = eq.process(0, x);
                if i >= 1024 {
                    sum_sq += y * y;
                }
            }
            (sum_sq / (n - 1024) as f32).sqrt()
        };

        eq.update(EqBands {
            bass_db: 10.0,
            mid_db: 0.0,
            treble_db: 0.0,
        });
        assert!(measure_rms(&mut eq, 60.0) > measure_rms(&mut eq, 8000.0) * 2.0);

        eq.update(EqBands {
            bass_db: 0.0,
            mid_db: 0.0,
            treble_db: 10.0,
        });
        assert!(measure_rms(&mut eq, 8000.0) > measure_rms(&mut eq, 60.0) * 2.0);
    }
}
