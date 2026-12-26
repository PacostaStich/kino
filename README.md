<p align="center">
  <img src="assets/kino-icon.png" alt="Kino logo" width="96" />
</p>

<h1 align="center">Kino</h1>

<p align="center">
  A blazing-fast, clean desktop media player <strong>written in Rust</strong> and powered by FFmpeg.
</p>

<p align="center">
  <a href="https://github.com/PacostaStich/kino/releases/tag/v0.1.2"><img alt="Release" src="https://img.shields.io/badge/release-v0.1.2-f2622a?style=flat-square" /></a>
  <a href="https://www.rust-lang.org/"><img alt="Built with Rust" src="https://img.shields.io/badge/built%20with-Rust-dea584?style=flat-square&logo=rust&logoColor=white" /></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/license-MIT-blue?style=flat-square" /></a>
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-informational?style=flat-square" />
</p>

<p align="center">
  <img src="docs/screenshots/player.png" alt="Kino video player with floating frosted-glass controls" width="900" />
</p>

---

## Overview

**Kino** is a modern, native desktop video and audio player **built from scratch in Rust** to stay fast, lightweight, and out of your way. It plays virtually any media format supported by FFmpeg inside a dark, distraction-free window with floating frosted-glass controls that gently fade out while you watch.

## Screenshots

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/screenshots/audio.png" alt="Kino audio mode with reactive ambient glow" /><br />
      <sub><strong>Audio mode</strong> — Minimal music view with a soft reactive glow</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/screenshots/settings.png" alt="Kino frosted-glass settings overlay" /><br />
      <sub><strong>Settings</strong> — Frosted-glass overlay for playback, look, and updates</sub>
    </td>
  </tr>
</table>

## Features

- **Native Rust performance** — Built for a small footprint, instant startup, low memory usage, and smooth playback directly inside a single app window (no separate helper programs launched during playback).
- **Hardware-accelerated video & native resolution** — Plays videos at their original resolution (including 1440p, 4K, and ultrawide) and uses graphics hardware decoding when available, falling back automatically when needed.
- **Universal format support** — Play video and audio files in MP4, MKV, WebM, AVI, MOV, MP3, FLAC, WAV, and many other formats.
- **Subtitles** — Displays text subtitle tracks built into video files as well as external `.srt`, `.vtt`, and `.ass`/`.ssa` files, with adjustable text size and drag-and-drop loading.
- **Distraction-free interface** — Dark, frameless window with floating frosted-glass controls that blur the video behind them and auto-hide during playback.
- **Audio-only mode** — Dedicated music view with subtle animated background colors that react to the audio.
- **Playback speed control** — Adjust speed from `0.5×` to `4.0×` while keeping voices and music at natural pitch.
- **Built-in 3-band equalizer** — Fine-tune **Bass**, **Mid**, and **Treble** (`-12 dB` to `+12 dB`) with ready-to-use presets.
- **Easy file opening** — Drag and drop files directly onto the window, pick them with the file dialog, or pass a file path when launching Kino.
- **Customizable settings** — Configure skip intervals (`5s` / `10s` / `15s` / `30s`), loop playback, autoplay, default volume, glass intensity, background blur, auto-hide delay, codec badges, and center feedback icons. Preferences are saved automatically.
- **Built-in updates** — Automatically checks for new versions from **Settings → Updates** (downloads and launches the installer on Windows and macOS, or opens the release page on Linux).
- **Native desktop integration** — Rounded frameless window, high-DPI display support, app icon, and desktop launcher/bundle packaging for Windows, macOS, and Linux.

## Requirements

- **Windows Installer:** Everything is included — **no separate FFmpeg installation is required**.
- **Building from source:**
  - **Rust** (`cargo`) and a C compiler.
  - **FFmpeg** development libraries (and `pkg-config` on macOS/Linux). Set `FFMPEG_DIR` if installed in a custom folder; on Windows, builds detect `Gyan.FFmpeg.Shared` automatically.

### Installing build dependencies

- **Windows:**
  ```powershell
  winget install Gyan.FFmpeg.Shared
  ```
- **macOS (Homebrew):**
  ```bash
  brew install ffmpeg pkg-config
  ```
- **Linux (Ubuntu / Debian):**
  ```bash
  sudo apt install pkg-config libavformat-dev libavcodec-dev libavutil-dev libswresample-dev libswscale-dev libasound2-dev libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxi-dev libgl1-mesa-dev
  ```

## Getting Started

### Windows Installer (Recommended)

Download **`Kino-0.1.2-setup.exe`** (~40 MB) from the [latest release](https://github.com/PacostaStich/kino/releases/latest) and run it. Everything needed for playback is bundled, no administrator privileges are required, and nothing is added to your system `PATH`.

> **Note:** Starting with **v0.1.2**, Kino includes an **in-app updater** (**Settings → Updates**). If you are on v0.1.1 or earlier, install this new setup once — future updates can be installed directly from inside Kino.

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

### Desktop Installation (macOS & Linux)

- **macOS** — Build a standalone `Kino.app` bundle and `.dmg` disk image (with FFmpeg bundled inside):
  ```bash
  cargo build --release
  bash packaging/macos/package.sh
  ```
- **Linux** — Install the binary, desktop entry, and app icon into `~/.local`:
  ```bash
  cargo build --release
  sh packaging/linux/install.sh
  ```

## Keyboard Shortcuts & Controls

| Input | Action |
| :--- | :--- |
| `Space` | Play / Pause |
| `←` / `→` | Skip back / forward (configurable interval) |
| `↑` / `↓` | Volume up / down (`5%` step) |
| `M` | Mute / Unmute |
| `C` | Toggle subtitles on / off |
| `F` | Toggle fullscreen |
| `O` | Open a media file |
| `,` | Open / close Settings |
| `Esc` | Close Settings / popup, or exit fullscreen |
| Click on video | Play / Pause |
| Double-click on video | Toggle fullscreen |
| Drag & drop | Open dropped media file |

## Settings Storage

Kino saves your preferences automatically as a JSON file at:

- **Windows:** `%APPDATA%\Kino\settings.json`
- **macOS:** `~/Library/Application Support/Kino/settings.json`
- **Linux:** `~/.config/kino/settings.json` (or `$XDG_CONFIG_HOME/kino/settings.json`)

## Known Limitations

- Hardware-accelerated zero-copy playback is currently enabled on Windows; macOS and Linux use fast software decoding with GPU color conversion.
- Playlist queues and image-based (bitmap) subtitle tracks are not supported yet.

## Security

Please see [SECURITY.md](SECURITY.md) for supported versions and how to report security issues.

## License

Released under the [MIT License](LICENSE) — © 2026 [PacostaStich](https://github.com/PacostaStich).
