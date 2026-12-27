use crate::player::PlayerState;
use crate::probe::MediaInfo;
use eframe::egui;
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LastPlaybackState {
    Stopped,
    Paused,
    Playing,
}

/// Bridge multipiattaforma per i controlli multimediali di sistema:
/// SMTC su Windows, Now Playing su macOS e MPRIS2 (via zbus) su Linux.
pub struct SystemMediaControls {
    controls: Option<MediaControls>,
    rx: Receiver<MediaControlEvent>,
    last_state: LastPlaybackState,
    last_position_sync: Instant,
    last_synced_pos_secs: f64,
    #[cfg(all(unix, not(target_os = "macos")))]
    last_volume: Option<f64>,
    cover_seq: u64,
    temp_cover_path: Option<PathBuf>,
    fallback_icon_path: Option<PathBuf>,
}

impl SystemMediaControls {
    pub fn new(hwnd: Option<*mut c_void>, egui_ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let now = Instant::now();

        let noop = |rx| Self {
            controls: None,
            rx,
            last_state: LastPlaybackState::Stopped,
            last_position_sync: now,
            last_synced_pos_secs: 0.0,
            #[cfg(all(unix, not(target_os = "macos")))]
            last_volume: None,
            cover_seq: 0,
            temp_cover_path: None,
            fallback_icon_path: None,
        };

        #[cfg(target_os = "windows")]
        if hwnd.is_none() {
            return noop(rx);
        }

        #[cfg(all(unix, not(target_os = "macos")))]
        if !has_dbus_session_bus() {
            return noop(rx);
        }

        let dbus_name = format!("kino.instance{}", std::process::id());
        let config = PlatformConfig {
            display_name: "Kino",
            dbus_name: &dbus_name,
            hwnd,
        };

        let mut controls = match MediaControls::new(config) {
            Ok(c) => c,
            Err(_) => return noop(rx),
        };

        let attached = controls.attach(move |ev| {
            let _ = tx.send(ev);
            egui_ctx.request_repaint();
        });
        if attached.is_err() {
            return noop(rx);
        }

        Self {
            controls: Some(controls),
            rx,
            last_state: LastPlaybackState::Stopped,
            last_position_sync: now,
            last_synced_pos_secs: 0.0,
            #[cfg(all(unix, not(target_os = "macos")))]
            last_volume: None,
            cover_seq: 0,
            temp_cover_path: None,
            fallback_icon_path: None,
        }
    }

    pub fn poll_events(&self) -> Vec<MediaControlEvent> {
        let mut events = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            events.push(ev);
        }
        events
    }

    pub fn update_media(&mut self, info: Option<&MediaInfo>) {
        let Some(info) = info else {
            self.remove_temp_cover();
            if let Some(controls) = &mut self.controls {
                let _ = controls.set_playback(MediaPlayback::Stopped);
            }
            self.last_state = LastPlaybackState::Stopped;
            self.last_synced_pos_secs = 0.0;
            self.last_position_sync = Instant::now();
            return;
        };

        if self.controls.is_none() {
            return;
        }

        let old_cover = self.temp_cover_path.take();
        let cover_path = if let Some(cover) = &info.cover_art {
            self.cover_seq = self.cover_seq.wrapping_add(1);
            let path = std::env::temp_dir().join(format!(
                "kino_cover_{}_{}.png",
                std::process::id(),
                self.cover_seq
            ));
            let saved = image::save_buffer(
                &path,
                &cover.rgba,
                cover.width,
                cover.height,
                image::ColorType::Rgba8,
            );
            if saved.is_ok() {
                self.temp_cover_path = Some(path.clone());
                Some(path)
            } else {
                None
            }
        } else if cfg!(target_os = "windows") {
            self.ensure_fallback_icon_path()
        } else {
            None
        };

        if let Some(prev) = old_cover {
            let _ = std::fs::remove_file(prev);
        }

        let cover_url = cover_path.as_deref().map(path_to_cover_url);
        let title = info.display_title();
        let artist_raw = info.metadata.display_artist();
        let album_raw = info.metadata.album.as_deref();

        // Su Windows passiamo "" per azzerare i metadati lasciati dal brano precedente in SMTC.
        let artist = if cfg!(target_os = "windows") {
            Some(artist_raw.unwrap_or(""))
        } else {
            artist_raw
        };
        let album = if cfg!(target_os = "windows") {
            Some(album_raw.unwrap_or(""))
        } else {
            album_raw
        };

        let duration = info
            .duration_secs
            .filter(|d| d.is_finite() && *d > 0.0)
            .map(Duration::from_secs_f64);

        if let Some(controls) = &mut self.controls {
            let _ = controls.set_metadata(MediaMetadata {
                title: Some(&title),
                artist,
                album,
                cover_url: cover_url.as_deref(),
                duration,
            });
        }
    }

    pub fn sync_playback(
        &mut self,
        state: &PlayerState,
        position_secs: f64,
        volume: f32,
        muted: bool,
    ) {
        let Some(controls) = &mut self.controls else {
            return;
        };

        let pos = position_secs.max(0.0);
        let target_state = match state {
            PlayerState::Playing => LastPlaybackState::Playing,
            PlayerState::Paused => LastPlaybackState::Paused,
            PlayerState::Idle | PlayerState::Ended | PlayerState::Error(_) => {
                LastPlaybackState::Stopped
            }
        };

        let elapsed = self.last_position_sync.elapsed().as_secs_f64();
        let state_changed = target_state != self.last_state;
        let expected_pos = match self.last_state {
            LastPlaybackState::Playing => self.last_synced_pos_secs + elapsed,
            LastPlaybackState::Paused | LastPlaybackState::Stopped => self.last_synced_pos_secs,
        };
        let jumped = (pos - expected_pos).abs() > 1.5;
        let periodic = target_state == LastPlaybackState::Playing && elapsed >= 5.0;

        if state_changed || jumped || periodic {
            let progress = Some(MediaPosition(Duration::from_secs_f64(pos)));
            let playback = match target_state {
                LastPlaybackState::Playing => MediaPlayback::Playing { progress },
                LastPlaybackState::Paused => MediaPlayback::Paused { progress },
                LastPlaybackState::Stopped => MediaPlayback::Stopped,
            };
            let _ = controls.set_playback(playback);
            self.last_state = target_state;
            self.last_synced_pos_secs = pos;
            self.last_position_sync = Instant::now();
        }

        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let effective_vol = if muted {
                0.0
            } else {
                volume.clamp(0.0, 1.0) as f64
            };
            let should_sync = self
                .last_volume
                .is_none_or(|prev| (prev - effective_vol).abs() > 0.005);
            if should_sync {
                let _ = controls.set_volume(effective_vol);
                self.last_volume = Some(effective_vol);
            }
        }
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        {
            let _ = (volume, muted);
        }
    }

    fn ensure_fallback_icon_path(&mut self) -> Option<PathBuf> {
        if let Some(existing) = &self.fallback_icon_path {
            if existing.is_file() {
                return Some(existing.clone());
            }
        }
        let path = std::env::temp_dir().join(format!("kino_icon_{}.png", std::process::id()));
        if std::fs::write(&path, crate::APP_ICON_PNG).is_ok() {
            self.fallback_icon_path = Some(path.clone());
            Some(path)
        } else {
            None
        }
    }

    fn remove_temp_cover(&mut self) {
        if let Some(path) = self.temp_cover_path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Drop for SystemMediaControls {
    fn drop(&mut self) {
        self.remove_temp_cover();
        if let Some(path) = self.fallback_icon_path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn has_dbus_session_bus() -> bool {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        if PathBuf::from(runtime_dir).join("bus").exists() {
            return true;
        }
    }
    false
}

/// Converte un percorso locale in URI `file://` compatibile con la piattaforma di souvlaki.
pub fn path_to_cover_url(path: &Path) -> String {
    #[cfg(target_os = "windows")]
    {
        // souvlaki 0.9 rimuove "file://" e passa la stringa a StorageFile::GetFileFromPathAsync.
        format!("file://{}", path.display())
    }
    #[cfg(not(target_os = "windows"))]
    {
        format!("file://{}", percent_encode_path(&path.to_string_lossy()))
    }
}

#[cfg(any(not(target_os = "windows"), test))]
fn percent_encode_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for byte in s.bytes() {
        let unreserved = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/');
        if unreserved {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Converte un URI `file://` (ricevuto da MPRIS `OpenUri`) in un percorso locale.
pub fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let raw_path = if let Some(after_localhost) = rest.strip_prefix("localhost/") {
        format!("/{after_localhost}")
    } else if rest.starts_with('/') {
        rest.to_owned()
    } else {
        return None;
    };
    let decoded = percent_decode(&raw_path)?;
    Some(PathBuf::from(decoded))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_decodes_file_uris() {
        assert_eq!(
            percent_encode_path("/tmp/My Song (1).png"),
            "/tmp/My%20Song%20%281%29.png"
        );
        assert_eq!(
            file_uri_to_path("file:///tmp/My%20Song%20%281%29.mkv"),
            Some(PathBuf::from("/tmp/My Song (1).mkv"))
        );
        assert_eq!(
            file_uri_to_path("file://localhost/home/user/video.mp4"),
            Some(PathBuf::from("/home/user/video.mp4"))
        );
        assert_eq!(file_uri_to_path("https://example.com/video.mp4"), None);
    }

    #[test]
    fn formats_cover_url_for_current_platform() {
        let path = Path::new(if cfg!(target_os = "windows") {
            r"C:\Temp\kino cover.png"
        } else {
            "/tmp/kino cover.png"
        });
        let url = path_to_cover_url(path);
        #[cfg(target_os = "windows")]
        assert_eq!(url, r"file://C:\Temp\kino cover.png");
        #[cfg(not(target_os = "windows"))]
        assert_eq!(url, "file:///tmp/kino%20cover.png");
    }
}
