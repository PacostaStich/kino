use eframe::egui;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShortcutAction {
    PlayPause,
    SeekBack,
    SeekForward,
    FrameBack,
    FrameForward,
    Screenshot,
    VolumeUp,
    VolumeDown,
    Mute,
    Subtitles,
    AudioDelayMinus,
    AudioDelayPlus,
    SubtitleDelayMinus,
    SubtitleDelayPlus,
    ResetSync,
    Playlist,
    PrevChapter,
    NextChapter,
    AspectRatio,
    PrevTrack,
    NextTrack,
    Fullscreen,
    MiniPlayer,
    OpenFile,
    Settings,
}

impl ShortcutAction {
    pub const ALL: [Self; 25] = [
        Self::PlayPause,
        Self::SeekBack,
        Self::SeekForward,
        Self::FrameBack,
        Self::FrameForward,
        Self::Screenshot,
        Self::VolumeUp,
        Self::VolumeDown,
        Self::Mute,
        Self::Subtitles,
        Self::AudioDelayMinus,
        Self::AudioDelayPlus,
        Self::SubtitleDelayMinus,
        Self::SubtitleDelayPlus,
        Self::ResetSync,
        Self::Playlist,
        Self::PrevChapter,
        Self::NextChapter,
        Self::AspectRatio,
        Self::PrevTrack,
        Self::NextTrack,
        Self::Fullscreen,
        Self::MiniPlayer,
        Self::OpenFile,
        Self::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::PlayPause => "Play / Pause",
            Self::SeekBack => "Skip backward",
            Self::SeekForward => "Skip forward",
            Self::FrameBack => "Previous frame",
            Self::FrameForward => "Next frame",
            Self::Screenshot => "Save screenshot",
            Self::VolumeUp => "Volume up",
            Self::VolumeDown => "Volume down",
            Self::Mute => "Mute / Unmute",
            Self::Subtitles => "Toggle subtitles",
            Self::AudioDelayMinus => "Audio delay -",
            Self::AudioDelayPlus => "Audio delay +",
            Self::SubtitleDelayMinus => "Subtitle delay -",
            Self::SubtitleDelayPlus => "Subtitle delay +",
            Self::ResetSync => "Reset A/V sync",
            Self::Playlist => "Toggle playlist",
            Self::PrevChapter => "Previous chapter",
            Self::NextChapter => "Next chapter",
            Self::AspectRatio => "Cycle aspect ratio",
            Self::PrevTrack => "Previous track",
            Self::NextTrack => "Next track",
            Self::Fullscreen => "Toggle fullscreen",
            Self::MiniPlayer => "Toggle mini player",
            Self::OpenFile => "Open file",
            Self::Settings => "Toggle settings",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::PlayPause => "Pause or resume playback",
            Self::SeekBack => "Jump backward by skip interval",
            Self::SeekForward => "Jump forward by skip interval",
            Self::FrameBack => "Step backward by a single video frame",
            Self::FrameForward => "Step forward by a single video frame",
            Self::Screenshot => "Save a clean PNG of the current video frame",
            Self::VolumeUp => "Increase volume by 5%",
            Self::VolumeDown => "Decrease volume by 5%",
            Self::Mute => "Silence or restore audio output",
            Self::Subtitles => "Show or hide active subtitle track",
            Self::AudioDelayMinus => "Advance audio by 50 ms relative to video",
            Self::AudioDelayPlus => "Delay audio by 50 ms relative to video",
            Self::SubtitleDelayMinus => "Show subtitles 50 ms earlier",
            Self::SubtitleDelayPlus => "Delay subtitles by 50 ms",
            Self::ResetSync => "Reset audio and subtitle delay to 0 ms",
            Self::Playlist => "Open or close the playlist panel",
            Self::PrevChapter => "Jump to the previous chapter marker",
            Self::NextChapter => "Jump to the next chapter marker",
            Self::AspectRatio => "Switch between video aspect ratio modes",
            Self::PrevTrack => "Play the previous item in the playlist",
            Self::NextTrack => "Play the next item in the playlist",
            Self::Fullscreen => "Enter or exit fullscreen mode",
            Self::MiniPlayer => "Enter or exit borderless always-on-top mini player",
            Self::OpenFile => "Show the open media dialog",
            Self::Settings => "Open or close this settings window",
        }
    }

    pub fn default_binding(self) -> &'static str {
        match self {
            Self::PlayPause => "Space",
            Self::SeekBack => "ArrowLeft",
            Self::SeekForward => "ArrowRight",
            Self::FrameBack => "Comma",
            Self::FrameForward => "Period",
            Self::Screenshot => "S",
            Self::VolumeUp => "ArrowUp",
            Self::VolumeDown => "ArrowDown",
            Self::Mute => "M",
            Self::Subtitles => "C",
            Self::AudioDelayMinus => "Minus",
            Self::AudioDelayPlus => "Plus",
            Self::SubtitleDelayMinus => "Ctrl+Minus",
            Self::SubtitleDelayPlus => "Ctrl+Plus",
            Self::ResetSync => "Backspace",
            Self::Playlist => "P",
            Self::PrevChapter => "OpenBracket",
            Self::NextChapter => "CloseBracket",
            Self::AspectRatio => "A",
            Self::PrevTrack => "PageUp",
            Self::NextTrack => "PageDown",
            Self::Fullscreen => "F",
            Self::MiniPlayer => "I",
            Self::OpenFile => "O",
            Self::Settings => "Ctrl+Comma",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ShortcutBindings {
    pub play_pause: String,
    pub seek_back: String,
    pub seek_forward: String,
    pub frame_back: String,
    pub frame_forward: String,
    pub screenshot: String,
    pub volume_up: String,
    pub volume_down: String,
    pub mute: String,
    pub subtitles: String,
    pub audio_delay_minus: String,
    pub audio_delay_plus: String,
    pub subtitle_delay_minus: String,
    pub subtitle_delay_plus: String,
    pub reset_sync: String,
    pub playlist: String,
    pub prev_chapter: String,
    pub next_chapter: String,
    pub aspect_ratio: String,
    pub prev_track: String,
    pub next_track: String,
    pub fullscreen: String,
    pub mini_player: String,
    pub open_file: String,
    pub settings: String,
}

impl Default for ShortcutBindings {
    fn default() -> Self {
        Self {
            play_pause: ShortcutAction::PlayPause.default_binding().to_owned(),
            seek_back: ShortcutAction::SeekBack.default_binding().to_owned(),
            seek_forward: ShortcutAction::SeekForward.default_binding().to_owned(),
            frame_back: ShortcutAction::FrameBack.default_binding().to_owned(),
            frame_forward: ShortcutAction::FrameForward.default_binding().to_owned(),
            screenshot: ShortcutAction::Screenshot.default_binding().to_owned(),
            volume_up: ShortcutAction::VolumeUp.default_binding().to_owned(),
            volume_down: ShortcutAction::VolumeDown.default_binding().to_owned(),
            mute: ShortcutAction::Mute.default_binding().to_owned(),
            subtitles: ShortcutAction::Subtitles.default_binding().to_owned(),
            audio_delay_minus: ShortcutAction::AudioDelayMinus.default_binding().to_owned(),
            audio_delay_plus: ShortcutAction::AudioDelayPlus.default_binding().to_owned(),
            subtitle_delay_minus: ShortcutAction::SubtitleDelayMinus
                .default_binding()
                .to_owned(),
            subtitle_delay_plus: ShortcutAction::SubtitleDelayPlus
                .default_binding()
                .to_owned(),
            reset_sync: ShortcutAction::ResetSync.default_binding().to_owned(),
            playlist: ShortcutAction::Playlist.default_binding().to_owned(),
            prev_chapter: ShortcutAction::PrevChapter.default_binding().to_owned(),
            next_chapter: ShortcutAction::NextChapter.default_binding().to_owned(),
            aspect_ratio: ShortcutAction::AspectRatio.default_binding().to_owned(),
            prev_track: ShortcutAction::PrevTrack.default_binding().to_owned(),
            next_track: ShortcutAction::NextTrack.default_binding().to_owned(),
            fullscreen: ShortcutAction::Fullscreen.default_binding().to_owned(),
            mini_player: ShortcutAction::MiniPlayer.default_binding().to_owned(),
            open_file: ShortcutAction::OpenFile.default_binding().to_owned(),
            settings: ShortcutAction::Settings.default_binding().to_owned(),
        }
    }
}

impl ShortcutBindings {
    pub fn get(&self, action: ShortcutAction) -> &str {
        match action {
            ShortcutAction::PlayPause => &self.play_pause,
            ShortcutAction::SeekBack => &self.seek_back,
            ShortcutAction::SeekForward => &self.seek_forward,
            ShortcutAction::FrameBack => &self.frame_back,
            ShortcutAction::FrameForward => &self.frame_forward,
            ShortcutAction::Screenshot => &self.screenshot,
            ShortcutAction::VolumeUp => &self.volume_up,
            ShortcutAction::VolumeDown => &self.volume_down,
            ShortcutAction::Mute => &self.mute,
            ShortcutAction::Subtitles => &self.subtitles,
            ShortcutAction::AudioDelayMinus => &self.audio_delay_minus,
            ShortcutAction::AudioDelayPlus => &self.audio_delay_plus,
            ShortcutAction::SubtitleDelayMinus => &self.subtitle_delay_minus,
            ShortcutAction::SubtitleDelayPlus => &self.subtitle_delay_plus,
            ShortcutAction::ResetSync => &self.reset_sync,
            ShortcutAction::Playlist => &self.playlist,
            ShortcutAction::PrevChapter => &self.prev_chapter,
            ShortcutAction::NextChapter => &self.next_chapter,
            ShortcutAction::AspectRatio => &self.aspect_ratio,
            ShortcutAction::PrevTrack => &self.prev_track,
            ShortcutAction::NextTrack => &self.next_track,
            ShortcutAction::Fullscreen => &self.fullscreen,
            ShortcutAction::MiniPlayer => &self.mini_player,
            ShortcutAction::OpenFile => &self.open_file,
            ShortcutAction::Settings => &self.settings,
        }
    }

    pub fn get_mut(&mut self, action: ShortcutAction) -> &mut String {
        match action {
            ShortcutAction::PlayPause => &mut self.play_pause,
            ShortcutAction::SeekBack => &mut self.seek_back,
            ShortcutAction::SeekForward => &mut self.seek_forward,
            ShortcutAction::FrameBack => &mut self.frame_back,
            ShortcutAction::FrameForward => &mut self.frame_forward,
            ShortcutAction::Screenshot => &mut self.screenshot,
            ShortcutAction::VolumeUp => &mut self.volume_up,
            ShortcutAction::VolumeDown => &mut self.volume_down,
            ShortcutAction::Mute => &mut self.mute,
            ShortcutAction::Subtitles => &mut self.subtitles,
            ShortcutAction::AudioDelayMinus => &mut self.audio_delay_minus,
            ShortcutAction::AudioDelayPlus => &mut self.audio_delay_plus,
            ShortcutAction::SubtitleDelayMinus => &mut self.subtitle_delay_minus,
            ShortcutAction::SubtitleDelayPlus => &mut self.subtitle_delay_plus,
            ShortcutAction::ResetSync => &mut self.reset_sync,
            ShortcutAction::Playlist => &mut self.playlist,
            ShortcutAction::PrevChapter => &mut self.prev_chapter,
            ShortcutAction::NextChapter => &mut self.next_chapter,
            ShortcutAction::AspectRatio => &mut self.aspect_ratio,
            ShortcutAction::PrevTrack => &mut self.prev_track,
            ShortcutAction::NextTrack => &mut self.next_track,
            ShortcutAction::Fullscreen => &mut self.fullscreen,
            ShortcutAction::MiniPlayer => &mut self.mini_player,
            ShortcutAction::OpenFile => &mut self.open_file,
            ShortcutAction::Settings => &mut self.settings,
        }
    }

    /// Assegna una scorciatoia e libera eventuali azioni che usavano la stessa combinazione.
    pub fn assign(&mut self, action: ShortcutAction, binding: String) {
        if !binding.is_empty() {
            for other in ShortcutAction::ALL {
                if other != action && self.get(other) == binding {
                    self.get_mut(other).clear();
                }
            }
        }
        *self.get_mut(action) = binding;
    }

    pub fn reset_action(&mut self, action: ShortcutAction) {
        self.assign(action, action.default_binding().to_owned());
    }

    pub fn sanitized(mut self) -> Self {
        for action in ShortcutAction::ALL {
            let current = self.get(action).trim().to_owned();
            if !current.is_empty() && parse_shortcut(&current).is_none() {
                *self.get_mut(action) = action.default_binding().to_owned();
            } else {
                *self.get_mut(action) = current;
            }
        }
        // Migrazione trasparente dai file settings.json precedenti:
        // prima del frame stepping, Settings usava "Comma" che ora è assegnato a FrameBack.
        if self.settings == "Comma" && self.frame_back == "Comma" {
            let migrated = ShortcutAction::Settings.default_binding().to_owned();
            let already_used = ShortcutAction::ALL
                .iter()
                .any(|&a| a != ShortcutAction::Settings && self.get(a) == migrated);
            self.settings = if already_used {
                String::new()
            } else {
                migrated
            };
        }
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedShortcut {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: egui::Key,
}

impl ParsedShortcut {
    fn modifiers_match(self, m: egui::Modifiers) -> bool {
        let ctrl_ok = if cfg!(target_os = "macos") {
            (m.command || m.ctrl) == self.ctrl
        } else {
            m.ctrl == self.ctrl
        };
        // On ANSI/US layouts typing '+' requires Shift+'=' while on ISO/Italian layouts
        // and numpads '+' has shift=false. Accept Key::Plus regardless of Shift when
        // the binding does not require Shift explicitly.
        let shift_ok = if self.key == egui::Key::Plus && !self.shift {
            true
        } else {
            m.shift == self.shift
        };
        ctrl_ok && m.alt == self.alt && shift_ok
    }

    pub fn matches_input(self, input: &egui::InputState) -> bool {
        if !input.key_pressed(self.key) {
            return false;
        }
        self.modifiers_match(input.modifiers)
    }

    pub fn matches_input_no_repeat(self, input: &egui::InputState) -> bool {
        let pressed_fresh = input.events.iter().any(|ev| {
            matches!(
                ev,
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    ..
                } if *key == self.key
            )
        });
        if !pressed_fresh {
            return false;
        }
        self.modifiers_match(input.modifiers)
    }
}

pub fn parse_shortcut(spec: &str) -> Option<ParsedShortcut> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == "+" {
        return Some(ParsedShortcut {
            ctrl: false,
            alt: false,
            shift: false,
            key: egui::Key::Plus,
        });
    }
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut key: Option<egui::Key> = None;

    for part in trimmed.split('+') {
        let token = part.trim();
        match token.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "cmd" | "command" => ctrl = true,
            "alt" | "option" => alt = true,
            "shift" => shift = true,
            _ => {
                if key.is_some() {
                    return None;
                }
                key = name_to_key(token);
            }
        }
    }

    Some(ParsedShortcut {
        ctrl,
        alt,
        shift,
        key: key?,
    })
}

pub fn encode_shortcut(modifiers: egui::Modifiers, key: egui::Key) -> Option<String> {
    let key_name = key_to_name(key)?;
    let mut parts = Vec::with_capacity(4);
    if if cfg!(target_os = "macos") {
        modifiers.command || modifiers.ctrl
    } else {
        modifiers.ctrl
    } {
        parts.push("Ctrl");
    }
    if modifiers.alt {
        parts.push("Alt");
    }
    if modifiers.shift {
        parts.push("Shift");
    }
    parts.push(key_name);
    Some(parts.join("+"))
}

pub fn format_shortcut_display(spec: &str) -> String {
    let Some(parsed) = parse_shortcut(spec) else {
        return "Unbound".to_owned();
    };
    let mut parts = Vec::with_capacity(4);
    if parsed.ctrl {
        parts.push(if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        });
    }
    if parsed.alt {
        parts.push(if cfg!(target_os = "macos") {
            "⌥"
        } else {
            "Alt"
        });
    }
    if parsed.shift {
        parts.push("Shift");
    }
    parts.push(key_display_name(parsed.key));
    parts.join(" + ")
}

/// Formatta un tooltip `Label (Shortcut)` omettendo le parentesi se la scorciatoia non è assegnata.
pub fn format_tooltip_with_shortcut(label: &str, spec: &str) -> String {
    if parse_shortcut(spec).is_none() {
        return label.to_owned();
    }
    format!("{label} ({})", format_shortcut_display(spec))
}

/// Formatta un tooltip con una coppia di scorciatoie `Label (A / B)`, omettendo eventuali voci non assegnate.
pub fn format_tooltip_with_pair(label: &str, first: &str, second: &str) -> String {
    match (parse_shortcut(first), parse_shortcut(second)) {
        (Some(_), Some(_)) => format!(
            "{label} ({} / {})",
            format_shortcut_display(first),
            format_shortcut_display(second)
        ),
        (Some(_), None) => format!("{label} ({})", format_shortcut_display(first)),
        (None, Some(_)) => format!("{label} ({})", format_shortcut_display(second)),
        (None, None) => label.to_owned(),
    }
}

pub fn shortcut_pressed(input: &egui::InputState, spec: &str) -> bool {
    parse_shortcut(spec).is_some_and(|s| s.matches_input(input))
}

pub fn shortcut_pressed_no_repeat(input: &egui::InputState, spec: &str) -> bool {
    parse_shortcut(spec).is_some_and(|s| s.matches_input_no_repeat(input))
}

fn key_display_name(key: egui::Key) -> &'static str {
    use egui::Key;
    match key {
        Key::ArrowLeft => "←",
        Key::ArrowRight => "→",
        Key::ArrowUp => "↑",
        Key::ArrowDown => "↓",
        Key::PageUp => "PgUp",
        Key::PageDown => "PgDn",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::Comma => ",",
        Key::Period => ".",
        Key::Slash => "/",
        Key::Backslash => "\\",
        Key::Minus => "-",
        Key::Plus => "+",
        Key::Equals => "=",
        Key::Semicolon => ";",
        Key::Quote => "'",
        Key::Backtick => "`",
        Key::Space => "Space",
        Key::Enter => "Enter",
        Key::Tab => "Tab",
        Key::Backspace => "Backspace",
        Key::Delete => "Delete",
        Key::Insert => "Insert",
        Key::Home => "Home",
        Key::End => "End",
        _ => key_to_name(key).unwrap_or("?"),
    }
}

pub fn key_to_name(key: egui::Key) -> Option<&'static str> {
    use egui::Key;
    Some(match key {
        Key::A => "A",
        Key::B => "B",
        Key::C => "C",
        Key::D => "D",
        Key::E => "E",
        Key::F => "F",
        Key::G => "G",
        Key::H => "H",
        Key::I => "I",
        Key::J => "J",
        Key::K => "K",
        Key::L => "L",
        Key::M => "M",
        Key::N => "N",
        Key::O => "O",
        Key::P => "P",
        Key::Q => "Q",
        Key::R => "R",
        Key::S => "S",
        Key::T => "T",
        Key::U => "U",
        Key::V => "V",
        Key::W => "W",
        Key::X => "X",
        Key::Y => "Y",
        Key::Z => "Z",
        Key::Num0 => "0",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::Num7 => "7",
        Key::Num8 => "8",
        Key::Num9 => "9",
        Key::Space => "Space",
        Key::ArrowLeft => "ArrowLeft",
        Key::ArrowRight => "ArrowRight",
        Key::ArrowUp => "ArrowUp",
        Key::ArrowDown => "ArrowDown",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::Home => "Home",
        Key::End => "End",
        Key::Insert => "Insert",
        Key::Delete => "Delete",
        Key::Backspace => "Backspace",
        Key::Enter => "Enter",
        Key::Tab => "Tab",
        Key::Comma => "Comma",
        Key::Period => "Period",
        Key::Slash => "Slash",
        Key::Backslash => "Backslash",
        Key::Minus => "Minus",
        Key::Plus => "Plus",
        Key::Equals => "Equals",
        Key::Semicolon => "Semicolon",
        Key::Quote => "Quote",
        Key::OpenBracket => "OpenBracket",
        Key::CloseBracket => "CloseBracket",
        Key::Backtick => "Backtick",
        Key::F1 => "F1",
        Key::F2 => "F2",
        Key::F3 => "F3",
        Key::F4 => "F4",
        Key::F5 => "F5",
        Key::F6 => "F6",
        Key::F7 => "F7",
        Key::F8 => "F8",
        Key::F9 => "F9",
        Key::F10 => "F10",
        Key::F11 => "F11",
        Key::F12 => "F12",
        _ => return None,
    })
}

fn name_to_key(name: &str) -> Option<egui::Key> {
    use egui::Key;
    Some(match name.to_ascii_lowercase().as_str() {
        "a" => Key::A,
        "b" => Key::B,
        "c" => Key::C,
        "d" => Key::D,
        "e" => Key::E,
        "f" => Key::F,
        "g" => Key::G,
        "h" => Key::H,
        "i" => Key::I,
        "j" => Key::J,
        "k" => Key::K,
        "l" => Key::L,
        "m" => Key::M,
        "n" => Key::N,
        "o" => Key::O,
        "p" => Key::P,
        "q" => Key::Q,
        "r" => Key::R,
        "s" => Key::S,
        "t" => Key::T,
        "u" => Key::U,
        "v" => Key::V,
        "w" => Key::W,
        "x" => Key::X,
        "y" => Key::Y,
        "z" => Key::Z,
        "0" | "num0" => Key::Num0,
        "1" | "num1" => Key::Num1,
        "2" | "num2" => Key::Num2,
        "3" | "num3" => Key::Num3,
        "4" | "num4" => Key::Num4,
        "5" | "num5" => Key::Num5,
        "6" | "num6" => Key::Num6,
        "7" | "num7" => Key::Num7,
        "8" | "num8" => Key::Num8,
        "9" | "num9" => Key::Num9,
        "space" => Key::Space,
        "arrowleft" | "left" => Key::ArrowLeft,
        "arrowright" | "right" => Key::ArrowRight,
        "arrowup" | "up" => Key::ArrowUp,
        "arrowdown" | "down" => Key::ArrowDown,
        "pageup" | "pgup" => Key::PageUp,
        "pagedown" | "pgdn" => Key::PageDown,
        "home" => Key::Home,
        "end" => Key::End,
        "insert" => Key::Insert,
        "delete" => Key::Delete,
        "backspace" => Key::Backspace,
        "enter" | "return" => Key::Enter,
        "tab" => Key::Tab,
        "comma" | "," => Key::Comma,
        "period" | "." => Key::Period,
        "slash" | "/" => Key::Slash,
        "backslash" | "\\" => Key::Backslash,
        "minus" | "-" => Key::Minus,
        "plus" => Key::Plus,
        "equals" | "=" => Key::Equals,
        "semicolon" | ";" => Key::Semicolon,
        "quote" | "'" => Key::Quote,
        "openbracket" | "[" => Key::OpenBracket,
        "closebracket" | "]" => Key::CloseBracket,
        "backtick" | "`" => Key::Backtick,
        "f1" => Key::F1,
        "f2" => Key::F2,
        "f3" => Key::F3,
        "f4" => Key::F4,
        "f5" => Key::F5,
        "f6" => Key::F6,
        "f7" => Key::F7,
        "f8" => Key::F8,
        "f9" => Key::F9,
        "f10" => Key::F10,
        "f11" => Key::F11,
        "f12" => Key::F12,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ResumePlaybackMode {
    /// Chiede con un banner se riprendere dal punto salvato
    #[default]
    Ask,
    /// Riprende automaticamente dal punto salvato
    Auto,
    /// Disattiva il salvataggio e la ripresa della posizione
    Off,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ToneMappingMode {
    /// Tone mapping automatico HDR -> SDR (ITU-R BT.2390)
    #[default]
    Auto,
    /// Curva filmica ACES per alte luci cinematografiche
    Aces,
    /// Compressione morbida Reinhard con preservazione della luminanza
    Reinhard,
    /// Disattiva il tone mapping HDR -> SDR
    Off,
}

impl ToneMappingMode {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Aces, Self::Reinhard, Self::Off];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Aces => "ACES",
            Self::Reinhard => "Soft",
            Self::Off => "Off",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Auto => "Auto (BT.2390 HDR → SDR)",
            Self::Aces => "ACES filmic tone mapping",
            Self::Reinhard => "Soft Reinhard tone mapping",
            Self::Off => "Off (passthrough)",
        }
    }

    pub fn to_shader_id(self) -> i32 {
        match self {
            Self::Off => 0,
            Self::Auto => 1,
            Self::Aces => 2,
            Self::Reinhard => 3,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppSettings {
    /// Durata salto avanti/indietro in secondi (es. 5, 10, 15, 30)
    pub seek_step_secs: f64,
    /// Ripeti automaticamente il file al termine
    pub loop_playback: bool,
    /// Avvia subito la riproduzione all'apertura di un file
    pub autoplay_on_open: bool,
    /// Ripresa della riproduzione per video di durata superiore a 15 minuti
    pub resume_playback: ResumePlaybackMode,
    /// Usa la decodifica video hardware quando disponibile (con fallback automatico a software)
    pub hardware_acceleration: bool,
    /// Modalità di tone mapping automatico da HDR a SDR
    pub hdr_tone_mapping: ToneMappingMode,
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
    /// Scorciatoie da tastiera personalizzabili
    pub shortcuts: ShortcutBindings,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            seek_step_secs: 5.0,
            loop_playback: true,
            autoplay_on_open: true,
            resume_playback: ResumePlaybackMode::Ask,
            hardware_acceleration: true,
            hdr_tone_mapping: ToneMappingMode::Auto,
            default_volume: 0.8,
            glass_intensity: 0.72,
            frosted_blur: true,
            hud_hide_delay_secs: 1.5,
            show_codec_badges: true,
            show_center_feedback: true,
            subtitle_size: 1.0,
            shortcuts: ShortcutBindings::default(),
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
        self.shortcuts = self.shortcuts.sanitized();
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

pub(crate) fn config_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .map(|p| p.join("Kino"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|h| h.join("Library").join("Application Support").join("Kino"))
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|p| p.join("kino"))
    }
}

fn settings_file_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("settings.json"))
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
            hdr_tone_mapping: ToneMappingMode::Aces,
            ..Default::default()
        }
        .sanitized();

        assert_eq!(s.seek_step_secs, 5.0);
        assert_eq!(s.default_volume, 1.0);
        assert_eq!(s.glass_intensity, 0.0);
        assert_eq!(s.hud_hide_delay_secs, 1.5);
        assert_eq!(s.hdr_tone_mapping, ToneMappingMode::Aces);
        assert_eq!(AppSettings::default().hdr_tone_mapping, ToneMappingMode::Auto);

        let json = serde_json::to_string(&s).unwrap();
        let parsed: AppSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, s);
    }

    #[test]
    fn shortcuts_parse_assign_and_sanitize() {
        let mut sc = ShortcutBindings::default();
        assert_eq!(format_shortcut_display(&sc.seek_back), "←");
        assert_eq!(format_shortcut_display(&sc.frame_back), ",");
        assert_eq!(format_shortcut_display(&sc.frame_forward), ".");
        assert_eq!(format_shortcut_display(&sc.screenshot), "S");
        assert_eq!(format_shortcut_display(&sc.mini_player), "I");
        let expected_settings = if cfg!(target_os = "macos") {
            "⌘ + ,"
        } else {
            "Ctrl + ,"
        };
        assert_eq!(format_shortcut_display(&sc.settings), expected_settings);
        let expected_ctrl_o = if cfg!(target_os = "macos") {
            "⌘ + O"
        } else {
            "Ctrl + O"
        };
        assert_eq!(format_shortcut_display("Ctrl+O"), expected_ctrl_o);
        assert_eq!(format_shortcut_display(&sc.audio_delay_plus), "+");
        assert_eq!(format_shortcut_display(&sc.audio_delay_minus), "-");
        let expected_ctrl_plus = if cfg!(target_os = "macos") {
            "⌘ + +"
        } else {
            "Ctrl + +"
        };
        assert_eq!(
            format_shortcut_display(&sc.subtitle_delay_plus),
            expected_ctrl_plus
        );
        assert_eq!(parse_shortcut("+").map(|p| p.key), Some(egui::Key::Plus));

        // Legacy settings.json had settings="Comma" and no frame_back field -> migrates settings to Ctrl+Comma
        let legacy: ShortcutBindings =
            serde_json::from_str(r#"{"settings":"Comma"}"#).unwrap();
        let migrated = legacy.sanitized();
        assert_eq!(migrated.frame_back, "Comma");
        assert_eq!(migrated.settings, "Ctrl+Comma");

        // Dynamic tooltip helpers reflect current bindings and omit Unbound entries
        assert_eq!(
            format_tooltip_with_shortcut("Settings & Credits", &sc.settings),
            format!("Settings & Credits ({expected_settings})")
        );
        assert_eq!(
            format_tooltip_with_shortcut("Settings & Credits", ""),
            "Settings & Credits"
        );
        assert_eq!(
            format_tooltip_with_pair("Chapters", &sc.prev_chapter, &sc.next_chapter),
            "Chapters ([ / ])"
        );
        assert_eq!(
            format_tooltip_with_pair("Chapters", "", "CloseBracket"),
            "Chapters (])"
        );
        assert_eq!(format_tooltip_with_pair("Chapters", "", ""), "Chapters");

        // Reassigning a key clears the previous owner so no silent duplicate remains
        sc.assign(ShortcutAction::Mute, "Space".to_owned());
        assert_eq!(sc.mute, "Space");
        assert_eq!(sc.play_pause, "");
        assert_eq!(format_shortcut_display(&sc.play_pause), "Unbound");

        sc.play_pause = "NotARealKey".to_owned();
        let sc = sc.sanitized();
        assert_eq!(sc.play_pause, "Space");
    }
}
