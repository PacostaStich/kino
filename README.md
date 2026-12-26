<p align="center">
  <img src="assets/kino-icon.png" alt="Kino logo" width="96" />
</p>

<h1 align="center">Kino</h1>

<p align="center">
  A blazing-fast, clean desktop media player <strong>written in Rust</strong> and powered by FFmpeg.
</p>

<p align="center">
  <a href="https://github.com/PacostaStich/kino/releases/tag/v0.1.0"><img alt="Release" src="https://img.shields.io/badge/release-v0.1.0-f2622a?style=flat-square" /></a>
  <a href="https://www.rust-lang.org/"><img alt="Built with Rust" src="https://img.shields.io/badge/built%20with-Rust-dea584?style=flat-square&logo=rust&logoColor=white" /></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/license-MIT-blue?style=flat-square" /></a>
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20%7C%20macOS-informational?style=flat-square" />
</p>

---

## Overview

**Kino** is a modern, native desktop video and audio player **built from scratch in Rust** to stay fast, lightweight, and out of your way. It plays virtually any media format supported by FFmpeg inside a dark, distraction-free window with floating frosted-glass controls that gently fade out while you watch.

## Features

- **Native Rust performance** — Written in pure Rust for a tiny footprint, instant startup, and smooth, responsive playback.
- **Universal format support** — Play video and audio files in MP4, MKV, WebM, AVI, MOV, MP3, FLAC, WAV, and many other formats handled by FFmpeg.
- **Distraction-free interface** — Dark, frameless window with floating frosted-glass controls that blur the video behind them and auto-hide during playback.
- **Audio-only mode** — Dedicated music view with subtle animated background colors that react to the audio.
- **Playback speed control** — Adjust speed from `0.5×` to `4.0×` while keeping voices and music at natural pitch.
- **Built-in 3-band equalizer** — Fine-tune **Bass**, **Mid**, and **Treble** (`-12 dB` to `+12 dB`) with ready-to-use presets.
- **Easy file opening** — Drag and drop files directly onto the window, pick them with the file dialog, or pass a file path when launching Kino.
- **Customizable settings** — Configure skip intervals (`5s` / `10s` / `15s` / `30s`), loop playback, autoplay, default volume, glass intensity, background blur, auto-hide delay, codec badges, and center feedback icons. Preferences are saved automatically.
- **Crisp Windows integration** — Rounded corners, dark mode title styling, sharp scaling on high-DPI displays, and a multi-resolution app icon.

## Requirements

- **Windows Installer:** Everything is included — **no separate FFmpeg installation is required** (`ffmpeg.exe` and `ffprobe.exe` essentials 9.1 are bundled right next to `kino.exe`).
- **Building from source:**
  - **FFmpeg** (both `ffmpeg` and `ffprobe`) available in your system `PATH` (or placed in the same folder as `kino.exe`).
  - **Rust** toolchain (`cargo`).
  - On Windows, the MSVC build toolchain (`rc.exe`) or GNU toolchain (`windres`) is used to embed the app icon and manifest.

> **Tip (Windows source builds):** You can install FFmpeg quickly using [winget](https://learn.microsoft.com/windows/package-manager/winget/):
> ```powershell
> winget install Gyan.FFmpeg
> ```

## Getting Started

### Windows Installer (Recommended)

Download **`Kino-0.1.0-setup.exe`** (~61 MB) from the [latest release](https://github.com/PacostaStich/kino/releases/latest) and run it. FFmpeg is bundled, no administrator privileges are required, and nothing is added to your system `PATH`.

### Build from Source

Clone the repository and build the release binary:

```bash
git clone https://github.com/PacostaStich/kino.git
cd kino
cargo build --release
```

Run Kino directly:

```bash
cargo run --release
```

Or open a media file immediately from the command line:

```bash
kino path/to/video.mkv
```

## Keyboard Shortcuts & Controls

| Input | Action |
| :--- | :--- |
| `Space` | Play / Pause |
| `←` / `→` | Skip back / forward (configurable interval) |
| `↑` / `↓` | Volume up / down (`5%` step) |
| `M` | Mute / Unmute |
| `F` | Toggle fullscreen |
| `O` | Open a media file |
| `,` | Open / close Settings |
| `Esc` | Close Settings / popup, or exit fullscreen |
| Click on video | Play / Pause |
| Double-click on video | Toggle fullscreen |
| Drag & drop | Open dropped media file |

## Settings Storage

Kino saves your preferences automatically as a JSON file:

- **Windows:** `%APPDATA%\Kino\settings.json`
- **Linux / macOS:** `~/.config/kino/settings.json` (or `$XDG_CONFIG_HOME/kino/settings.json`)

## Known Limitations (v0.1.0)

- Requires a separate FFmpeg installation (`ffmpeg` and `ffprobe`) available in `PATH`.
- Subtitle tracks and playlist queues are not included yet.
- Videos wider than `1920px` are automatically scaled down to `1920px` during playback for smooth decoding.

## Security

Please see [SECURITY.md](SECURITY.md) for supported versions and how to report security issues.

## License

Released under the [MIT License](LICENSE) — © 2026 [PacostaStich](https://github.com/PacostaStich).
