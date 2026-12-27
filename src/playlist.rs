use crate::media_controls::file_uri_to_path;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const PLAYLIST_EXTENSIONS: &[&str] = &["m3u", "m3u8", "pls"];

const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "webm", "avi", "mov", "m4v", "flv", "wmv", "ts", "m2ts", "mpg", "mpeg", "ogv",
    "3gp", "mp3", "flac", "wav", "ogg", "opus", "m4a", "aac", "wma", "alac", "aiff", "aif", "wv",
    "ape", "ac3", "dts",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistItem {
    pub path: PathBuf,
    pub title: String,
    pub duration_secs: Option<u64>,
}

impl PlaylistItem {
    pub fn from_path(path: PathBuf) -> Self {
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Unknown")
            .to_string();
        Self {
            path,
            title,
            duration_secs: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoveOutcome {
    Unchanged,
    CurrentChanged(PathBuf),
    BecameEmpty,
}

pub fn is_playlist_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| PLAYLIST_EXTENSIONS.iter().any(|s| ext.eq_ignore_ascii_case(s)))
}

pub fn is_media_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| MEDIA_EXTENSIONS.iter().any(|s| ext.eq_ignore_ascii_case(s)))
}

fn resolve_entry_path(raw: &str, base_dir: Option<&Path>) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return None;
    }
    if lower.starts_with("file://") {
        return file_uri_to_path(trimmed);
    }
    let p = Path::new(trimmed);
    if p.is_absolute() {
        Some(p.to_path_buf())
    } else if let Some(dir) = base_dir {
        Some(dir.join(p))
    } else {
        Some(p.to_path_buf())
    }
}

pub fn load_playlist_file(path: &Path) -> Result<Vec<PlaylistItem>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Could not read playlist: {e}"))?;
    let raw = String::from_utf8_lossy(&bytes);
    let content = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let base_dir = path.parent();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());

    let items = match ext.as_deref() {
        Some("pls") => parse_pls(content, base_dir),
        _ => parse_m3u(content, base_dir),
    };
    if items.is_empty() {
        return Err("No playable local entries found in playlist.".to_string());
    }
    Ok(items)
}

fn parse_m3u(content: &str, base_dir: Option<&Path>) -> Vec<PlaylistItem> {
    let mut items = Vec::new();
    let mut pending_title: Option<String> = None;
    let mut pending_dur: Option<u64> = None;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            let (dur_str, title_str) = rest.split_once(',').unwrap_or((rest, ""));
            pending_dur = dur_str
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|d| d.is_finite() && *d > 0.0)
                .map(|d| d.round() as u64);
            let t = title_str.trim();
            pending_title = if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            };
            continue;
        }
        if line.starts_with('#') {
            continue;
        }

        if let Some(entry_path) = resolve_entry_path(line, base_dir) {
            let title = pending_title.take().unwrap_or_else(|| {
                entry_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Unknown")
                    .to_string()
            });
            items.push(PlaylistItem {
                path: entry_path,
                title,
                duration_secs: pending_dur.take(),
            });
        } else {
            pending_title = None;
            pending_dur = None;
        }
    }
    items
}

fn parse_pls(content: &str, base_dir: Option<&Path>) -> Vec<PlaylistItem> {
    use std::collections::BTreeMap;
    let mut files: BTreeMap<usize, String> = BTreeMap::new();
    let mut titles: BTreeMap<usize, String> = BTreeMap::new();
    let mut lengths: BTreeMap<usize, u64> = BTreeMap::new();

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('[') || line.starts_with('#') || line.starts_with(';')
        {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key_lower = key.trim().to_ascii_lowercase();
        let val = val.trim();
        if let Some(num) = key_lower.strip_prefix("file").and_then(|s| s.parse::<usize>().ok()) {
            files.insert(num, val.to_string());
        } else if let Some(num) = key_lower
            .strip_prefix("title")
            .and_then(|s| s.parse::<usize>().ok())
        {
            if !val.is_empty() {
                titles.insert(num, val.to_string());
            }
        } else if let Some(num) = key_lower
            .strip_prefix("length")
            .and_then(|s| s.parse::<usize>().ok())
        {
            if let Ok(secs) = val.parse::<i64>() {
                if secs > 0 {
                    lengths.insert(num, secs as u64);
                }
            }
        }
    }

    let mut items = Vec::new();
    for (idx, raw_path) in files {
        if let Some(entry_path) = resolve_entry_path(&raw_path, base_dir) {
            let title = titles.remove(&idx).unwrap_or_else(|| {
                entry_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Unknown")
                    .to_string()
            });
            items.push(PlaylistItem {
                path: entry_path,
                title,
                duration_secs: lengths.remove(&idx),
            });
        }
    }
    items
}

pub fn save_m3u8(path: &Path, items: &[PlaylistItem]) -> Result<(), String> {
    let mut out = String::from("#EXTM3U\n");
    for item in items {
        let dur = item.duration_secs.map(|d| d as i64).unwrap_or(-1);
        let title = item.title.replace(['\r', '\n'], " ");
        out.push_str(&format!("#EXTINF:{dur},{title}\n"));
        out.push_str(&item.path.to_string_lossy());
        out.push('\n');
    }
    std::fs::write(path, out).map_err(|e| format!("Could not save playlist: {e}"))
}

pub fn expand_paths(paths: &[PathBuf]) -> Vec<PlaylistItem> {
    let mut out = Vec::new();
    for path in paths {
        if path.is_dir() {
            if let Ok(entries) = std::fs::read_dir(path) {
                let mut files: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_file() && is_media_file(p))
                    .collect();
                files.sort();
                for f in files {
                    out.push(PlaylistItem::from_path(f));
                }
            }
        } else if is_playlist_file(path) {
            if let Ok(loaded) = load_playlist_file(path) {
                out.extend(loaded);
            }
        } else if path.is_file() {
            out.push(PlaylistItem::from_path(path.clone()));
        }
    }
    out
}

pub struct Playlist {
    items: Vec<PlaylistItem>,
    current: Option<usize>,
    repeat: RepeatMode,
    shuffle: bool,
    shuffle_order: Vec<usize>,
    shuffle_pos: usize,
    rng_state: u64,
}

impl Playlist {
    pub fn new(repeat: RepeatMode) -> Self {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15)
            ^ (Instant::now().elapsed().as_nanos() as u64)
            ^ 0x517C_C1B7_2722_0A95;
        Self {
            items: Vec::new(),
            current: None,
            repeat,
            shuffle: false,
            shuffle_order: Vec::new(),
            shuffle_pos: 0,
            rng_state: seed.max(1),
        }
    }

    pub fn items(&self) -> &[PlaylistItem] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn current_index(&self) -> Option<usize> {
        self.current
    }

    #[allow(dead_code)]
    pub fn current_item(&self) -> Option<&PlaylistItem> {
        self.current.and_then(|i| self.items.get(i))
    }

    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    pub fn set_repeat(&mut self, mode: RepeatMode) {
        self.repeat = mode;
    }

    pub fn cycle_repeat(&mut self) -> RepeatMode {
        self.repeat = match self.repeat {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        };
        self.repeat
    }

    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn toggle_shuffle(&mut self) {
        self.shuffle = !self.shuffle;
        if self.shuffle {
            self.rebuild_shuffle_order();
        } else {
            self.shuffle_order.clear();
            self.shuffle_pos = 0;
        }
    }

    pub fn should_loop_current_track(&self) -> bool {
        self.repeat == RepeatMode::One || (self.repeat == RepeatMode::All && self.items.len() <= 1)
    }

    #[allow(dead_code)]
    pub fn set_single(&mut self, path: PathBuf) {
        self.set_items(vec![PlaylistItem::from_path(path)], 0);
    }

    pub fn set_items(&mut self, items: Vec<PlaylistItem>, start_index: usize) {
        self.items = items;
        if self.items.is_empty() {
            self.current = None;
            self.shuffle_order.clear();
            self.shuffle_pos = 0;
        } else {
            self.current = Some(start_index.min(self.items.len() - 1));
            if self.shuffle {
                self.rebuild_shuffle_order();
            }
        }
    }

    pub fn append_items(&mut self, items: Vec<PlaylistItem>) -> Option<usize> {
        if items.is_empty() {
            return None;
        }
        let was_empty = self.items.is_empty();
        let first_new = self.items.len();
        self.items.extend(items);
        if was_empty {
            self.current = Some(0);
            if self.shuffle {
                self.rebuild_shuffle_order();
            }
            Some(0)
        } else {
            if self.shuffle {
                for idx in first_new..self.items.len() {
                    self.shuffle_order.push(idx);
                }
            }
            None
        }
    }

    pub fn select(&mut self, index: usize) -> Option<PathBuf> {
        if index >= self.items.len() {
            return None;
        }
        self.current = Some(index);
        if self.shuffle {
            if let Some(pos) = self.shuffle_order.iter().position(|&i| i == index) {
                self.shuffle_pos = pos;
            } else {
                self.rebuild_shuffle_order();
            }
        }
        Some(self.items[index].path.clone())
    }

    pub fn remove(&mut self, index: usize) -> RemoveOutcome {
        if index >= self.items.len() {
            return RemoveOutcome::Unchanged;
        }
        self.items.remove(index);
        if self.items.is_empty() {
            self.current = None;
            self.shuffle_order.clear();
            self.shuffle_pos = 0;
            return RemoveOutcome::BecameEmpty;
        }

        let outcome = match self.current {
            Some(cur) if cur == index => {
                let next_cur = index.min(self.items.len() - 1);
                self.current = Some(next_cur);
                RemoveOutcome::CurrentChanged(self.items[next_cur].path.clone())
            }
            Some(cur) if cur > index => {
                self.current = Some(cur - 1);
                RemoveOutcome::Unchanged
            }
            _ => RemoveOutcome::Unchanged,
        };

        if self.shuffle {
            self.shuffle_order.retain(|&i| i != index);
            for slot in &mut self.shuffle_order {
                if *slot > index {
                    *slot -= 1;
                }
            }
            if let Some(cur) = self.current {
                self.shuffle_pos = self
                    .shuffle_order
                    .iter()
                    .position(|&i| i == cur)
                    .unwrap_or(0);
            } else {
                self.shuffle_pos = 0;
            }
        }

        outcome
    }

    pub fn move_item(&mut self, from: usize, to: usize) {
        if from >= self.items.len() || to >= self.items.len() || from == to {
            return;
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);

        let remap = |idx: usize| -> usize {
            if idx == from {
                to
            } else if from < to && idx > from && idx <= to {
                idx - 1
            } else if to < from && idx >= to && idx < from {
                idx + 1
            } else {
                idx
            }
        };

        if let Some(cur) = self.current {
            self.current = Some(remap(cur));
        }
        if self.shuffle {
            for slot in &mut self.shuffle_order {
                *slot = remap(*slot);
            }
            if let Some(cur) = self.current {
                self.shuffle_pos = self
                    .shuffle_order
                    .iter()
                    .position(|&i| i == cur)
                    .unwrap_or(0);
            }
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.current = None;
        self.shuffle_order.clear();
        self.shuffle_pos = 0;
    }

    pub fn next_auto(&mut self) -> Option<PathBuf> {
        if self.items.is_empty() {
            return None;
        }
        if self.repeat == RepeatMode::One {
            return self.current.map(|i| self.items[i].path.clone());
        }
        if self.shuffle {
            self.ensure_shuffle_order();
            if self.shuffle_pos + 1 < self.shuffle_order.len() {
                self.shuffle_pos += 1;
                let idx = self.shuffle_order[self.shuffle_pos];
                self.current = Some(idx);
                return Some(self.items[idx].path.clone());
            } else if self.repeat == RepeatMode::All {
                self.shuffle_pos = 0;
                let idx = self.shuffle_order[0];
                self.current = Some(idx);
                return Some(self.items[idx].path.clone());
            } else {
                return None;
            }
        }

        let cur = self.current.unwrap_or(0);
        if cur + 1 < self.items.len() {
            self.current = Some(cur + 1);
            Some(self.items[cur + 1].path.clone())
        } else if self.repeat == RepeatMode::All {
            self.current = Some(0);
            Some(self.items[0].path.clone())
        } else {
            None
        }
    }

    pub fn next_manual(&mut self) -> Option<PathBuf> {
        if self.items.len() <= 1 {
            return None;
        }
        if self.shuffle {
            self.ensure_shuffle_order();
            self.shuffle_pos = (self.shuffle_pos + 1) % self.shuffle_order.len();
            let idx = self.shuffle_order[self.shuffle_pos];
            self.current = Some(idx);
            return Some(self.items[idx].path.clone());
        }
        let cur = self.current.unwrap_or(0);
        if cur + 1 < self.items.len() {
            self.current = Some(cur + 1);
            Some(self.items[cur + 1].path.clone())
        } else if self.repeat != RepeatMode::Off {
            self.current = Some(0);
            Some(self.items[0].path.clone())
        } else {
            None
        }
    }

    pub fn prev_manual(&mut self) -> Option<PathBuf> {
        if self.items.len() <= 1 {
            return None;
        }
        if self.shuffle {
            self.ensure_shuffle_order();
            self.shuffle_pos = if self.shuffle_pos == 0 {
                self.shuffle_order.len() - 1
            } else {
                self.shuffle_pos - 1
            };
            let idx = self.shuffle_order[self.shuffle_pos];
            self.current = Some(idx);
            return Some(self.items[idx].path.clone());
        }
        let cur = self.current.unwrap_or(0);
        if cur > 0 {
            self.current = Some(cur - 1);
            Some(self.items[cur - 1].path.clone())
        } else if self.repeat != RepeatMode::Off {
            let last = self.items.len() - 1;
            self.current = Some(last);
            Some(self.items[last].path.clone())
        } else {
            None
        }
    }

    pub fn has_next(&self) -> bool {
        if self.items.len() <= 1 {
            return false;
        }
        if self.shuffle || self.repeat != RepeatMode::Off {
            return true;
        }
        self.current.is_some_and(|c| c + 1 < self.items.len())
    }

    pub fn has_prev(&self) -> bool {
        if self.items.len() <= 1 {
            return false;
        }
        if self.shuffle || self.repeat != RepeatMode::Off {
            return true;
        }
        self.current.is_some_and(|c| c > 0)
    }

    pub fn update_current_metadata(&mut self, title: String, duration_secs: Option<f64>) {
        if let Some(cur) = self.current {
            if let Some(item) = self.items.get_mut(cur) {
                let trimmed = title.trim();
                if !trimmed.is_empty() {
                    item.title = trimmed.to_string();
                }
                if let Some(dur) = duration_secs.filter(|d| d.is_finite() && *d > 0.0) {
                    item.duration_secs = Some(dur.round() as u64);
                }
            }
        }
    }

    fn next_rand(&mut self) -> u64 {
        let mut x = self.rng_state.max(1);
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        x
    }

    fn ensure_shuffle_order(&mut self) {
        if self.shuffle_order.len() != self.items.len() {
            self.rebuild_shuffle_order();
        }
    }

    fn rebuild_shuffle_order(&mut self) {
        let len = self.items.len();
        self.shuffle_order.clear();
        if len == 0 {
            self.shuffle_pos = 0;
            return;
        }
        let mut rest: Vec<usize> = (0..len)
            .filter(|&i| Some(i) != self.current)
            .collect();
        for i in (1..rest.len()).rev() {
            let j = (self.next_rand() as usize) % (i + 1);
            rest.swap(i, j);
        }
        if let Some(cur) = self.current {
            self.shuffle_order.push(cur);
        }
        self.shuffle_order.extend(rest);
        self.shuffle_pos = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_items(names: &[&str]) -> Vec<PlaylistItem> {
        names
            .iter()
            .map(|n| PlaylistItem {
                path: PathBuf::from(n),
                title: n.to_string(),
                duration_secs: Some(120),
            })
            .collect()
    }

    #[test]
    fn parses_and_saves_m3u8() {
        let dir = std::env::temp_dir().join("kino_playlist_m3u8_test");
        let _ = std::fs::create_dir_all(&dir);
        let pl_path = dir.join("mix.m3u8");
        let content = "#EXTM3U\n#EXTINF:185,Track One\ntrack1.mp3\n#EXTINF:-1,Remote\nhttps://example.com/live.mp3\n#EXTINF:90,Track Two\nsub/track2.flac\n";
        std::fs::write(&pl_path, content).unwrap();

        let items = load_playlist_file(&pl_path).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "Track One");
        assert_eq!(items[0].duration_secs, Some(185));
        assert_eq!(items[0].path, dir.join("track1.mp3"));
        assert_eq!(items[1].title, "Track Two");
        assert_eq!(items[1].duration_secs, Some(90));
        assert_eq!(items[1].path, dir.join("sub/track2.flac"));

        let saved_path = dir.join("saved.m3u8");
        save_m3u8(&saved_path, &items).unwrap();
        let reloaded = load_playlist_file(&saved_path).unwrap();
        assert_eq!(reloaded, items);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_pls_playlist() {
        let dir = std::env::temp_dir().join("kino_playlist_pls_test");
        let _ = std::fs::create_dir_all(&dir);
        let pl_path = dir.join("list.pls");
        let content = "[playlist]\nFile2=second.mp3\nTitle2=Second\nLength2=210\nFile1=first.mkv\nTitle1=First\nLength1=-1\nNumberOfEntries=2\nVersion=2\n";
        std::fs::write(&pl_path, content).unwrap();

        let items = load_playlist_file(&pl_path).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "First");
        assert_eq!(items[0].duration_secs, None);
        assert_eq!(items[0].path, dir.join("first.mkv"));
        assert_eq!(items[1].title, "Second");
        assert_eq!(items[1].duration_secs, Some(210));
        assert_eq!(items[1].path, dir.join("second.mp3"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn expands_directory_with_media_files() {
        let dir = std::env::temp_dir().join("kino_playlist_dir_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("02.mp3"), b"").unwrap();
        std::fs::write(dir.join("01.mkv"), b"").unwrap();
        std::fs::write(dir.join("notes.txt"), b"").unwrap();

        let items = expand_paths(&[dir.clone()]);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "01.mkv");
        assert_eq!(items[1].title, "02.mp3");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn repeat_modes_and_auto_advance() {
        let mut pl = Playlist::new(RepeatMode::Off);
        pl.set_items(mk_items(&["a.mp3", "b.mp3"]), 0);
        assert_eq!(pl.next_auto(), Some(PathBuf::from("b.mp3")));
        assert_eq!(pl.next_auto(), None);

        pl.set_repeat(RepeatMode::All);
        assert_eq!(pl.next_auto(), Some(PathBuf::from("a.mp3")));

        pl.set_repeat(RepeatMode::One);
        assert!(pl.should_loop_current_track());
        assert_eq!(pl.next_auto(), Some(PathBuf::from("a.mp3")));
        assert_eq!(pl.cycle_repeat(), RepeatMode::Off);
    }

    #[test]
    fn shuffle_visits_all_items() {
        let mut pl = Playlist::new(RepeatMode::Off);
        pl.set_items(mk_items(&["a", "b", "c", "d"]), 1);
        pl.toggle_shuffle();
        assert_eq!(pl.current_index(), Some(1));

        let mut visited = vec![pl.current_index().unwrap()];
        while let Some(_) = pl.next_auto() {
            visited.push(pl.current_index().unwrap());
        }
        visited.sort();
        assert_eq!(visited, vec![0, 1, 2, 3]);
    }

    #[test]
    fn remove_and_move_preserve_current_item() {
        let mut pl = Playlist::new(RepeatMode::Off);
        pl.set_items(mk_items(&["a", "b", "c", "d"]), 2);

        pl.move_item(0, 3); // [b, c, d, a], current 'c' moved from 2 -> 1
        assert_eq!(pl.current_index(), Some(1));
        assert_eq!(pl.current_item().unwrap().title, "c");

        assert_eq!(pl.remove(0), RemoveOutcome::Unchanged); // [c, d, a], current 0
        assert_eq!(pl.current_index(), Some(0));
        assert_eq!(pl.current_item().unwrap().title, "c");

        assert_eq!(
            pl.remove(0),
            RemoveOutcome::CurrentChanged(PathBuf::from("d"))
        );
        assert_eq!(pl.remove(0), RemoveOutcome::CurrentChanged(PathBuf::from("a")));
        assert_eq!(pl.remove(0), RemoveOutcome::BecameEmpty);
        assert!(pl.is_empty());
    }
}
