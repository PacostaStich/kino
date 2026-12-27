use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppSettings {
    /// Durata salto avanti/indietro in secondi (es. 5, 10, 15, 30)
    pub seek_step_secs: f64,
    /// Ripeti automaticamente il file al termine
    pub loop_playback: bool,
    /// Avvia subito la riproduzione all'apertura di un file
    pub autoplay_on_open: bool,
    /// Usa la decodifica video hardware quando disponibile (con fallback automatico a software)
    pub hardware_acceleration: bool,
    /// Volume iniziale all'avvio (0.0..=1.0)
    pub default_volume: f32,
    /// Intensità dell'effetto Frosted Glass sulle pillole (0.0..=1.0)
    pub glass_intensity: f32,
    /// Sfocatura reale del video dietro le pillole (Frosted Glass)
    pub frosted_blur: bool,
    /// Ritardo auto-hide HUD in secondi (0.0 = mai nascondere)
    pub hud_hide_delay_secs: f32,
    /// Mostra badge codec/risoluzione nella pillola superiore
    pub show_codec_badges: bool,
    /// Mostra icona di feedback animata al centro
    pub show_center_feedback: bool,
    /// Scala dimensione testo sottotitoli (0.85, 1.0, 1.25)
    pub subtitle_size: f32,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            seek_step_secs: 5.0,
            loop_playback: true,
            autoplay_on_open: true,
            hardware_acceleration: true,
            default_volume: 0.8,
            glass_intensity: 0.72,
            frosted_blur: true,
            hud_hide_delay_secs: 1.5,
            show_codec_badges: true,
            show_center_feedback: true,
            subtitle_size: 1.0,
        }
    }
}

impl AppSettings {
    pub fn sanitized(mut self) -> Self {
        if ![5.0, 10.0, 15.0, 30.0].contains(&self.seek_step_secs) {
            self.seek_step_secs = 5.0;
        }
        self.default_volume = self.default_volume.clamp(0.0, 1.0);
        self.glass_intensity = self.glass_intensity.clamp(0.0, 1.0);
        if self.hud_hide_delay_secs < 0.0 || !self.hud_hide_delay_secs.is_finite() {
            self.hud_hide_delay_secs = 1.5;
        }
        if ![0.85_f32, 1.0, 1.25].contains(&self.subtitle_size) {
            self.subtitle_size = 1.0;
        }
        self
    }

    pub fn load() -> Self {
        let Some(path) = settings_file_path() else {
            return Self::default();
        };
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str::<Self>(&raw)
            .map(Self::sanitized)
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = settings_file_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }
}

fn settings_file_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .map(|p| p.join("Kino").join("settings.json"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|h| {
                h.join("Library")
                    .join("Application Support")
                    .join("Kino")
                    .join("settings.json")
            })
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|p| p.join("kino").join("settings.json"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_sanitize_settings() {
        let s = AppSettings {
            seek_step_secs: 999.0,
            default_volume: 1.5,
            glass_intensity: -0.2,
            hud_hide_delay_secs: -1.0,
            ..Default::default()
        }
        .sanitized();

        assert_eq!(s.seek_step_secs, 5.0);
        assert_eq!(s.default_volume, 1.0);
        assert_eq!(s.glass_intensity, 0.0);
        assert_eq!(s.hud_hide_delay_secs, 1.5);

        let json = serde_json::to_string(&s).unwrap();
        let parsed: AppSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, s);
    }
}
