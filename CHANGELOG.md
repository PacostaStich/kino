# Changelog

All notable changes to Kino are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.2] - 2026-12-26

### Added
- **Built-in in-app updater** — Kino now checks for newer versions automatically in the background and lets you check, download, and install updates right from **Settings → Updates**. *(Note: users on v0.1.1 or earlier should install `Kino-0.1.2-setup.exe` manually once to get the built-in updater; future releases can then be updated directly inside the app.)*

### Changed
- **Much lower memory usage and smoother playback** — Tightened video, subtitle, and font memory usage, streamlined media file reading, and applied bounded buffering to prevent unnecessary memory spikes.
- **Smarter hardware acceleration** — Hardware-accelerated video decoding is now applied selectively for ultra-high-resolution videos (above 1440p) for a better balance between smoothness and memory efficiency.

## [0.1.1] - 2026-12-26

### Added
- **Built-in subtitles support** — Load external subtitle files (SRT, WebVTT, ASS/SSA) or select text subtitle tracks embedded inside video files, with adjustable text size and quick toggle (`C`).

### Changed
- **Native resolution playback** — Videos wider than `1920px` (such as 1440p, 4K, and ultrawide files) now play at their original resolution instead of being scaled down.
- **Much lower memory usage and smoother playback** — Hardware-accelerated video decoding is enabled automatically on supported graphics cards (with automatic fallback when needed), and playback runs directly inside Kino without spawning separate background helper programs.
- **Simpler Windows installer** — No separate media executables (`ffmpeg.exe` / `ffprobe.exe`) are needed anymore; only the required runtime libraries are included alongside the app.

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
