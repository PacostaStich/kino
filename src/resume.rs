use crate::settings::config_dir;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Durata minima di un video (15 minuti) per abilitare il salvataggio della posizione.
pub const MIN_RESUME_DURATION_SECS: f64 = 15.0 * 60.0;
/// Posizione minima (secondi) oltre la quale vale la pena salvare la ripresa.
pub const MIN_RESUME_POSITION_SECS: f64 = 5.0;
/// Margine finale (secondi) entro il quale il video è considerato completato.
pub const END_CLEAR_MARGIN_SECS: f64 = 10.0;
/// Percentuale di avanzamento oltre la quale il video è considerato completato.
pub const END_CLEAR_RATIO: f64 = 0.98;
/// Numero massimo di voci conservate nella cronologia di ripresa.
const MAX_RESUME_ENTRIES: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResumeEntry {
    pub position_secs: f64,
    pub duration_secs: f64,
    pub updated_at: u64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ResumeStore {
    entries: HashMap<String, ResumeEntry>,
}

impl ResumeStore {
    pub fn load() -> Self {
        let Some(path) = resume_file_path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let mut store = serde_json::from_str::<Self>(&raw).unwrap_or_default();
        store.entries.retain(|_, e| {
            e.duration_secs.is_finite()
                && e.position_secs.is_finite()
                && e.duration_secs > MIN_RESUME_DURATION_SECS
                && is_resumable_position(e.position_secs, e.duration_secs)
        });
        store.prune();
        store
    }

    pub fn save(&self) {
        let Some(path) = resume_file_path() else {
            return;
        };
        self.save_to(&path);
    }

    pub fn save_to(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }

    /// Legge la posizione salvata prima ancora del probe (usata per la ripresa automatica).
    pub fn peek(&self, path: &Path) -> Option<f64> {
        let key = normalize_media_key(path);
        let entry = self.entries.get(&key)?;
        if entry.duration_secs > MIN_RESUME_DURATION_SECS
            && is_resumable_position(entry.position_secs, entry.duration_secs)
        {
            Some(entry.position_secs)
        } else {
            None
        }
    }

    /// Restituisce la posizione di ripresa valida per un video di durata nota.
    pub fn get(&self, path: &Path, duration_secs: f64) -> Option<f64> {
        if !duration_secs.is_finite() || duration_secs <= MIN_RESUME_DURATION_SECS {
            return None;
        }
        let key = normalize_media_key(path);
        let entry = self.entries.get(&key)?;
        if is_resumable_position(entry.position_secs, duration_secs) {
            Some(entry.position_secs)
        } else {
            None
        }
    }

    /// Aggiorna o rimuove la posizione salvata per `path`.
    /// Restituisce `true` se lo stato è cambiato e va salvato su disco.
    pub fn record(&mut self, path: &Path, position_secs: f64, duration_secs: f64) -> bool {
        if !duration_secs.is_finite()
            || !position_secs.is_finite()
            || duration_secs <= MIN_RESUME_DURATION_SECS
        {
            return false;
        }
        let key = normalize_media_key(path);
        if !is_resumable_position(position_secs, duration_secs) {
            return self.entries.remove(&key).is_some();
        }
        let now = unix_timestamp_secs();
        if let Some(existing) = self.entries.get_mut(&key) {
            let unchanged = (existing.position_secs - position_secs).abs() < 0.25
                && (existing.duration_secs - duration_secs).abs() < 0.5;
            if unchanged {
                return false;
            }
            existing.position_secs = position_secs;
            existing.duration_secs = duration_secs;
            existing.updated_at = now;
        } else {
            self.entries.insert(
                key,
                ResumeEntry {
                    position_secs,
                    duration_secs,
                    updated_at: now,
                },
            );
            self.prune();
        }
        true
    }

    /// Rimuove la posizione salvata per `path` (es. a fine riproduzione o "Start over").
    pub fn clear(&mut self, path: &Path) -> bool {
        let key = normalize_media_key(path);
        self.entries.remove(&key).is_some()
    }

    fn prune(&mut self) {
        if self.entries.len() <= MAX_RESUME_ENTRIES {
            return;
        }
        let mut by_age: Vec<(String, u64)> = self
            .entries
            .iter()
            .map(|(k, v)| (k.clone(), v.updated_at))
            .collect();
        by_age.sort_by_key(|(_, ts)| *ts);
        let to_remove = self.entries.len() - MAX_RESUME_ENTRIES;
        for (k, _) in by_age.into_iter().take(to_remove) {
            self.entries.remove(&k);
        }
    }
}

pub fn is_resumable_position(position_secs: f64, duration_secs: f64) -> bool {
    if !position_secs.is_finite() || !duration_secs.is_finite() || duration_secs <= 0.0 {
        return false;
    }
    let end_limit = (duration_secs - END_CLEAR_MARGIN_SECS)
        .min(duration_secs * END_CLEAR_RATIO)
        .max(MIN_RESUME_POSITION_SECS);
    position_secs >= MIN_RESUME_POSITION_SECS && position_secs < end_limit
}

pub fn normalize_media_key(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = resolved.to_string_lossy();
    #[cfg(target_os = "windows")]
    {
        let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
        stripped.replace('/', r"\").to_lowercase()
    }
    #[cfg(not(target_os = "windows"))]
    {
        raw.into_owned()
    }
}

fn resume_file_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("resume.json"))
}

fn unix_timestamp_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_videos_up_to_15_minutes_and_saves_longer_ones() {
        let mut store = ResumeStore::default();
        let short_video = Path::new("/tmp/short_clip.mkv");
        let exact_15m = Path::new("/tmp/exact_15m.mkv");
        let long_video = Path::new("/tmp/feature_film.mkv");

        assert!(!store.record(short_video, 120.0, 600.0));
        assert_eq!(store.get(short_video, 600.0), None);

        assert!(!store.record(exact_15m, 300.0, MIN_RESUME_DURATION_SECS));
        assert_eq!(store.get(exact_15m, MIN_RESUME_DURATION_SECS), None);

        let long_dur = MIN_RESUME_DURATION_SECS + 1.0;
        assert!(store.record(long_video, 421.5, long_dur));
        assert_eq!(store.get(long_video, long_dur), Some(421.5));
        assert_eq!(store.peek(long_video), Some(421.5));
    }

    #[test]
    fn clears_entry_near_start_or_end() {
        let mut store = ResumeStore::default();
        let movie = Path::new("/tmp/movie.mp4");
        let dur = 3600.0;

        assert!(store.record(movie, 1250.0, dur));
        assert_eq!(store.get(movie, dur), Some(1250.0));

        // Near the end (>= 98% or within last 10s) clears saved position
        assert!(store.record(movie, 3550.0, dur));
        assert_eq!(store.get(movie, dur), None);

        assert!(store.record(movie, 600.0, dur));
        // Restarted near beginning (< 5s) clears saved position
        assert!(store.record(movie, 2.0, dur));
        assert_eq!(store.get(movie, dur), None);
    }

    #[test]
    fn roundtrip_save_and_load_from_disk() {
        let dir = std::env::temp_dir().join(format!("kino_resume_test_{}", std::process::id()));
        let file = dir.join("resume.json");
        let movie = Path::new("/tmp/long_documentary.mkv");

        let mut store = ResumeStore::default();
        assert!(store.record(movie, 1842.25, 5400.0));
        store.save_to(&file);

        let loaded = ResumeStore::load_from(&file);
        assert_eq!(loaded.get(movie, 5400.0), Some(1842.25));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prunes_oldest_entries_beyond_limit() {
        let mut store = ResumeStore::default();
        for i in 0..(MAX_RESUME_ENTRIES + 15) {
            let key = format!("video_{i:04}.mkv");
            store.entries.insert(
                key,
                ResumeEntry {
                    position_secs: 100.0,
                    duration_secs: 3600.0,
                    updated_at: i as u64,
                },
            );
        }
        store.prune();
        assert_eq!(store.entries.len(), MAX_RESUME_ENTRIES);
        assert!(!store.entries.contains_key("video_0000.mkv"));
        assert!(store
            .entries
            .contains_key(&format!("video_{:04}.mkv", MAX_RESUME_ENTRIES + 14)));
    }
}
