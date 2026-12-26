# Changelog

All notable changes to Kino are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2026-12-26

### Added
- **Native desktop media player written in Rust** for a lightweight footprint, fast startup, and smooth playback.
- **Universal media playback** powered by FFmpeg (`ffmpeg` and `ffprobe`), supporting video and audio formats including MP4, MKV, WebM, AVI, MOV, MP3, FLAC, and WAV.
- **Frameless dark interface** with floating frosted-glass controls, optional background blur, auto-hide timer, codec/resolution badges, and center feedback animations.
- **Dedicated audio-only view** with animated background colors that react to the music.
- **Playback speed control** from `0.5×` to `4.0×` while preserving natural audio pitch.
- **3-band real-time equalizer** (Bass, Mid, Treble, `-12 dB` to `+12 dB`) with presets.
- **File opening workflows**: native file picker, drag and drop onto the window, and command-line launch (`kino <file>`).
- **Persistent settings** covering skip interval, loop playback, autoplay, default volume, frosted-glass intensity, background blur, HUD auto-hide delay, codec badges, and center feedback.
- **Keyboard shortcuts** for playback, seeking, volume, mute, fullscreen, opening files, and toggling settings.
- **Windows desktop polish**: rounded corners, dark mode integration, Per-Monitor v2 high-DPI scaling, and embedded multi-resolution app icon.
- Initial project documentation: `README.md`, `SECURITY.md`, `LICENSE` (MIT), and `CHANGELOG.md`.

### Known Limitations
- Requires `ffmpeg` and `ffprobe` to be installed and available in `PATH`.
- Videos wider than `1920px` are automatically scaled down to `1920px` during playback.
- Subtitles and playlists are not yet supported.
