//! Anteprime della timeline: un thread dedicato decodifica i keyframe richiesti
//! (vince sempre l'ultima richiesta) e la UI li conserva come texture in una piccola cache.

use crate::ffmpeg_ffi::ThumbContext;
use eframe::egui;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;

/// Larghezza/altezza massime della miniatura decodificata (in pixel).
pub const THUMB_MAX_W: u32 = 224;
pub const THUMB_MAX_H: u32 = 160;
/// Numero massimo di miniature tenute in memoria video.
const CACHE_CAPACITY: usize = 120;

struct ThumbResult {
    bucket: u32,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

enum WorkerMsg {
    Ready,
    Frame(ThumbResult),
    Missing(u32),
    Failed,
}

/// Dimensione di un "secchio" temporale: anteprime più fitte sui file brevi.
pub fn bucket_interval(duration: f64) -> f64 {
    (duration / 400.0).clamp(1.0, 10.0)
}

pub fn bucket_for(secs: f64, interval: f64) -> u32 {
    (secs.max(0.0) / interval.max(0.001)).floor() as u32
}

struct Worker {
    req_tx: Sender<u32>,
    res_rx: Receiver<WorkerMsg>,
}

impl Worker {
    fn spawn(path: PathBuf, interval: f64, ctx: egui::Context) -> Option<Self> {
        let (req_tx, req_rx) = mpsc::channel::<u32>();
        let (res_tx, res_rx) = mpsc::channel::<WorkerMsg>();
        thread::Builder::new()
            .name("kino-thumbs".into())
            .spawn(move || {
                let Ok(mut thumb) = ThumbContext::open(&path, THUMB_MAX_W, THUMB_MAX_H) else {
                    let _ = res_tx.send(WorkerMsg::Failed);
                    ctx.request_repaint();
                    return;
                };
                let (width, height) = thumb.size();
                let _ = res_tx.send(WorkerMsg::Ready);
                // Termina quando la UI chiude il canale (cambio file / ritorno alla home).
                while let Ok(mut bucket) = req_rx.recv() {
                    loop {
                        match req_rx.try_recv() {
                            Ok(newer) => bucket = newer,
                            Err(TryRecvError::Empty) => break,
                            Err(TryRecvError::Disconnected) => return,
                        }
                    }
                    let secs = (bucket as f64 + 0.5) * interval;
                    let msg = match thumb.grab(secs) {
                        Some((rgba, _pts)) => WorkerMsg::Frame(ThumbResult {
                            bucket,
                            width,
                            height,
                            rgba,
                        }),
                        None => WorkerMsg::Missing(bucket),
                    };
                    if res_tx.send(msg).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            })
            .ok()?;
        Some(Self { req_tx, res_rx })
    }
}

/// Cache UI delle anteprime per il file corrente.
pub struct ThumbnailCache {
    path: Option<PathBuf>,
    interval: f64,
    worker: Option<Worker>,
    failed: bool,
    textures: HashMap<u32, egui::TextureHandle>,
    order: VecDeque<u32>,
    missing: Vec<u32>,
    requested: Option<u32>,
    last_shown: Option<u32>,
}

impl Default for ThumbnailCache {
    fn default() -> Self {
        Self::new()
    }
}

impl ThumbnailCache {
    pub fn new() -> Self {
        Self {
            path: None,
            interval: 1.0,
            worker: None,
            failed: false,
            textures: HashMap::new(),
            order: VecDeque::new(),
            missing: Vec::new(),
            requested: None,
            last_shown: None,
        }
    }

    /// Dimentica il file corrente; il thread di decodifica si chiude da solo.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Prepara la cache per `path` (non apre nulla finché non serve un'anteprima).
    pub fn set_media(&mut self, path: Option<&Path>, duration: f64) {
        if self.path.as_deref() == path {
            return;
        }
        self.reset();
        self.path = path.map(Path::to_path_buf);
        self.interval = bucket_interval(duration);
    }

    pub fn is_pending(&self) -> bool {
        self.worker.is_some() && self.requested.is_some()
    }

    fn ensure_worker(&mut self, ctx: &egui::Context) -> bool {
        if self.worker.is_some() {
            return true;
        }
        if self.failed {
            return false;
        }
        let Some(path) = self.path.clone() else {
            return false;
        };
        self.worker = Worker::spawn(path, self.interval, ctx.clone());
        if self.worker.is_none() {
            self.failed = true;
        }
        self.worker.is_some()
    }

    /// Raccoglie i frame pronti dal thread e li carica come texture.
    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(worker) = &self.worker else {
            return;
        };
        let mut msgs = Vec::new();
        loop {
            match worker.res_rx.try_recv() {
                Ok(m) => msgs.push(m),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    msgs.push(WorkerMsg::Failed);
                    break;
                }
            }
        }
        for msg in msgs {
            match msg {
                WorkerMsg::Ready => {}
                WorkerMsg::Failed => {
                    self.worker = None;
                    self.failed = true;
                    self.requested = None;
                }
                WorkerMsg::Missing(bucket) => {
                    if !self.missing.contains(&bucket) {
                        self.missing.push(bucket);
                    }
                    if self.requested == Some(bucket) {
                        self.requested = None;
                    }
                }
                WorkerMsg::Frame(res) => {
                    let image = egui::ColorImage::from_rgba_unmultiplied(
                        [res.width as usize, res.height as usize],
                        &res.rgba,
                    );
                    let tex = ctx.load_texture(
                        format!("kino_thumb_{}", res.bucket),
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    if self.textures.insert(res.bucket, tex).is_none() {
                        self.order.push_back(res.bucket);
                    }
                    while self.order.len() > CACHE_CAPACITY {
                        if let Some(old) = self.order.pop_front() {
                            if Some(old) != self.last_shown {
                                self.textures.remove(&old);
                            } else {
                                self.order.push_back(old);
                            }
                        }
                    }
                    if self.requested == Some(res.bucket) {
                        self.requested = None;
                    }
                }
            }
        }
    }

    /// Ritorna la miniatura per `secs` (o l'ultima mostrata mentre la nuova viene decodificata).
    /// Il booleano indica se l'immagine corrisponde esattamente alla posizione richiesta.
    pub fn thumbnail_for(
        &mut self,
        ctx: &egui::Context,
        secs: f64,
    ) -> Option<(egui::TextureHandle, bool)> {
        if self.path.is_none() {
            return None;
        }
        let bucket = bucket_for(secs, self.interval);
        if let Some(tex) = self.textures.get(&bucket) {
            self.last_shown = Some(bucket);
            return Some((tex.clone(), true));
        }
        if !self.missing.contains(&bucket) && self.requested != Some(bucket) && self.ensure_worker(ctx) {
            if let Some(worker) = &self.worker {
                if worker.req_tx.send(bucket).is_ok() {
                    self.requested = Some(bucket);
                }
            }
        }
        self.last_shown
            .and_then(|b| self.textures.get(&b))
            .map(|t| (t.clone(), false))
    }

    /// `true` se il file non può fornire anteprime (nessun video o errore di apertura).
    pub fn unavailable(&self) -> bool {
        self.failed || self.path.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bucket_interval_scales_with_duration() {
        assert_eq!(bucket_interval(60.0), 1.0);
        assert_eq!(bucket_interval(2000.0), 5.0);
        assert_eq!(bucket_interval(36_000.0), 10.0);
    }

    #[test]
    fn bucket_for_is_monotonic_and_clamped() {
        assert_eq!(bucket_for(-3.0, 2.0), 0);
        assert_eq!(bucket_for(1.99, 2.0), 0);
        assert_eq!(bucket_for(2.0, 2.0), 1);
        assert_eq!(bucket_for(101.0, 5.0), 20);
    }
}
