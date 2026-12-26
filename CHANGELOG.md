# Changelog

Notable changes to Kino are listed here.

This file follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.2] - 2026-12-26

### Added
- Built-in updater that checks for new versions in the background and lets you check, download, and install updates from **Settings → Updates**. If you are on v0.1.1 or earlier, install `Kino-0.1.2-setup.exe` manually once to get this feature.

### Changed
- Lower memory usage during playback by cutting overhead in video, subtitle, and font handling, reading media files more efficiently, and capping internal buffers to avoid spikes.
- Hardware video decoding now kicks in only above 1440p to balance smoothness and memory usage.

## [0.1.1] - 2026-12-26

### Added
- Subtitle support for embedded text tracks and external SRT, WebVTT, and ASS/SSA files, with adjustable text size and a toggle shortcut (`C`).

### Changed
- Videos wider than `1920px` (such as 1440p, 4K, and ultrawide files) now play at their native resolution instead of being scaled down.
- Playback runs inside Kino with automatic hardware decoding when available (and software fallback), removing separate background helper processes and cutting memory usage.
- The Windows installer no longer bundles `ffmpeg.exe` and `ffprobe.exe`; it only ships the runtime libraries Kino needs.

## [0.1.0] - 2026-12-26

### Added
- First release of Kino, a desktop media player written in Rust.
- Video and audio playback via FFmpeg (`ffmpeg` and `ffprobe`), including MP4, MKV, WebM, AVI, MOV, MP3, FLAC, and WAV.
- Frameless dark window with translucent floating controls, optional background blur, auto-hide timer, codec and resolution badges, and center feedback icons.
- Dedicated audio view with animated background colors that react to the music.
- Playback speed control from `0.5×` to `4.0×` with natural pitch preservation.
- 3-band equalizer for Bass, Mid, and Treble (`-12 dB` to `+12 dB`) with presets.
- File opening via file picker, drag and drop, or command line (`kino <file>`).
- Persistent settings for skip interval, loop, autoplay, default volume, glass intensity, background blur, auto-hide delay, codec badges, and center feedback.
- Keyboard shortcuts for playback, seeking, volume, mute, fullscreen, opening files, and settings.
- Windows integration: rounded corners, dark mode, Per-Monitor v2 high-DPI scaling, and a multi-resolution app icon.
- Initial project files: `README.md`, `SECURITY.md`, `LICENSE` (MIT), and `CHANGELOG.md`.

### Known Limitations
- Requires `ffmpeg` and `ffprobe` to be installed and available in `PATH`.
- Videos wider than `1920px` are scaled down to `1920px` during playback.
- Subtitles and playlists are not yet supported.
