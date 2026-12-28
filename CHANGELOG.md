# Changelog

Notable changes to Kino are listed here.

This file follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.6] - 2026-12-28

### Added
- HDR video support for HDR10, HDR10+, HLG, and Dolby Vision, with automatic tone mapping to SDR so colors and brightness look natural on standard screens. Tone mapping also applies to timeline previews and the blurred controls background. An HDR badge appears in the top pill, and you can choose **Auto**, **ACES**, **Soft**, or **Off** from the picture menu or **Settings → Playback**.
- Resume playback for videos longer than 15 minutes. Choose **Ask**, **Auto**, or **Off** under **Settings → Playback**.
- Real-time audio and subtitle sync controls. Adjust audio delay in `50 ms` steps with `-` and `+`, subtitle delay with `Ctrl` + `-` and `Ctrl` + `+`, and press `Backspace` to reset both. Changes show on-screen feedback and are also available in the menus.
- Direct GPU video rendering on Windows to cut extra memory copies during hardware playback, with automatic fallback if the graphics driver does not support it.

### Changed
- **Settings → Shortcuts** now covers all 21 actions (up from 16), including audio and subtitle delay controls.

### Fixed
- The Linux AppImage now bundles the X11, Wayland, and keyboard libraries it loads at runtime, builds against FFmpeg 4.4 for wider compatibility with older distributions, includes a proper PNG icon, and uses the shorter filename `Kino-0.1.6-x86_64.AppImage`.

## [0.1.5] - 2026-12-27

### Added
- Timeline preview thumbnails. Hover over the progress bar to see a decoded frame from that timestamp without interrupting playback.
- Embedded chapter support with a chapter menu and `[` / `]` shortcuts to jump between sections.
- Picture controls for brightness, contrast, and aspect ratio (Auto, 16:9, 4:3, 21:9, 1:1, Stretch), plus support for the display aspect ratio stored in the file.
- Custom keyboard shortcuts under **Settings → Shortcuts** for all 16 actions, including Ctrl, Alt, and Shift combinations. Right-click a shortcut to reset it, or click **Reset shortcuts** to restore defaults.
- Scroll over the mute button to adjust volume; the icon shows the percentage while scrolling and fades back afterward.

### Fixed
- The speed button (`1x`) now matches the width and spacing of the other circular control buttons and expands into a pill for longer labels like `1.25x`.
- Fixed vertical alignment between icons and labels with descenders (such as *Brightness* and *Aspect ratio*) in the picture menu.

## [0.1.4] - 2026-12-27

### Added
- Built-in playlists. You can open multiple files, whole folders, or `.m3u`, `.m3u8`, and `.pls` files from the file picker, by dragging and dropping them onto the window, or from the command line. Reorder or remove tracks in the queue, switch between shuffle and repeat modes (off, all, or one), and save your queue as `.m3u8`. Press `P` to open or close the playlist, and `PageUp` or `PageDown` to jump between tracks.
- Image-based (bitmap) subtitles, including Blu-ray PGS, DVD, and DVB tracks, plus external `.sup` and `.idx` files.
- Embedded broadcast teletext (DVB teletext) subtitles.
- Direct GPU video rendering on macOS and Linux when the graphics driver supports it, reducing memory copies during hardware playback. Kino falls back to memory transfer automatically if the driver does not support it or the video is larger than the GPU limit.

### Changed
- Polished control alignment and added playlist icons across the interface.

## [0.1.3] - 2026-12-27

### Added
- Audio mode now reads embedded track metadata (title, artist, album, year, genre, and track number) and embedded cover art, tinting the background glow to match the cover.
- System media controls on Windows, macOS, and Linux. Media keys, lock-screen controls, and notification widgets now show track info and cover art and can play, pause, seek, and adjust volume.
- Hardware video decoding on Windows, macOS, and Linux, with automatic fallback to software decoding when needed and a toggle in **Settings → Playback**.

### Fixed
- Fixed 4K playback stuttering, freezing, or looping back to the start on Windows.
- Fixed crashes when closing Kino, skipping ahead or back in a video, or switching directly to another file, without giving up the low memory usage from v0.1.2.
- 4K 10-bit videos convert to displayable frames faster and use less memory.
- Decode errors now show an error card instead of silently restarting the video when loop is turned on.

### Changed
- Updated credits so the GitHub link opens the Kino repository.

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
