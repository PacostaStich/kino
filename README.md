<p align="center">
  <img src="assets/kino-icon.png" alt="Kino logo" width="96" />
</p>

<h1 align="center">Kino</h1>

<p align="center">
  A desktop video and audio player written in Rust, backed by FFmpeg.
</p>

<p align="center">
  <a href="https://github.com/PacostaStich/kino/releases/tag/v0.1.5"><img alt="Release" src="https://img.shields.io/badge/release-v0.1.5-f2622a?style=flat-square" /></a>
  <a href="https://www.rust-lang.org/"><img alt="Built with Rust" src="https://img.shields.io/badge/built%20with-Rust-dea584?style=flat-square&logo=rust&logoColor=white" /></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/license-MIT-blue?style=flat-square" /></a>
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-informational?style=flat-square" />
</p>

<p align="center">
  <img src="docs/screenshots/player.png" alt="Kino video player with floating frosted-glass controls" width="900" />
</p>

## Overview

Kino is a native desktop player written in Rust for local video and audio files. It plays most formats supported by FFmpeg in a dark window with translucent controls that hide automatically during playback.

## Screenshots

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/screenshots/audio.png" alt="Kino audio mode with cover art, track details, and reactive ambient glow" /><br />
      <sub>Audio mode with cover art, track details, and animated background colors</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/screenshots/settings.png" alt="Kino frosted-glass settings overlay" /><br />
      <sub>Settings overlay for playback, appearance, and updates</sub>
    </td>
  </tr>
</table>

## What it does

- Runs directly in a single app window with no separate helper programs launched during playback, keeping startup quick and memory usage low.
- Plays videos at their native resolution, including 1440p, 4K, and ultrawide files. Hardware video decoding is supported on Windows, macOS, and Linux (with direct zero-copy GPU rendering on macOS and Linux when supported by the graphics driver), falls back automatically when unavailable, and can be turned on or off from **Settings → Playback**.
- Integrates with system media controls on Windows, macOS, and Linux, including media keys, notification or lock-screen controls, track details, and cover art.
- Opens common video and audio formats through FFmpeg, including MP4, MKV, WebM, AVI, MOV, MP3, FLAC, and WAV.
- Supports embedded text, broadcast teletext, and image-based (bitmap) subtitles (such as Blu-ray PGS, DVD, and DVB tracks), plus external `.srt`, `.vtt`, `.ass`/`.ssa`, `.sup`, and `.idx` files, with adjustable text size and drag-and-drop loading.
- Includes built-in playlists: open multiple files, entire folders, or `.m3u`, `.m3u8`, and `.pls` playlists, reorder or remove tracks, switch between shuffle and repeat modes (off, repeat all, repeat one), and save your queue as `.m3u8`.
- Uses a dark, frameless window with translucent controls that blur the video behind them and hide while you watch.
- Includes a dedicated audio view with animated background colors that respond to playback.
- Changes playback speed from `0.5×` to `4.0×` while keeping pitch natural.
- Has a 3-band equalizer for Bass, Mid, and Treble (`-12 dB` to `+12 dB`) with built-in presets.
- Lets you open files, folders, or playlists via drag and drop, the file picker, or command-line paths.
- Saves preferences automatically, including skip interval (`5s`, `10s`, `15s`, `30s`), loop, autoplay, default volume, glass intensity, background blur, auto-hide delay, codec badges, and center feedback icons.
- Checks for new versions from **Settings → Updates**. On Windows and macOS it downloads and starts the installer; on Linux it opens the release page.
- Ships with rounded frameless windows, high-DPI scaling, an app icon, and packaging scripts for Windows, macOS, and Linux.

## Requirements

- Windows installer: everything needed for playback is included, so you do not need to install FFmpeg separately.
- Building from source: Rust (`cargo`), a C compiler, and FFmpeg development libraries (plus `pkg-config` on macOS and Linux). Set `FFMPEG_DIR` if FFmpeg is installed in a custom directory. On Windows, the build picks up `Gyan.FFmpeg.Shared` automatically.

### Installing build dependencies

Windows:
```powershell
winget install Gyan.FFmpeg.Shared
```

macOS (Homebrew):
```bash
brew install ffmpeg pkg-config
```

Linux (Ubuntu / Debian):
```bash
sudo apt install pkg-config libavformat-dev libavcodec-dev libavutil-dev libswresample-dev libswscale-dev libasound2-dev libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxi-dev libgl1-mesa-dev
```

## Getting Started

### Windows Installer (Recommended)

Download `Kino-0.1.5-setup.exe` (~40 MB) from the [latest release](https://github.com/PacostaStich/kino/releases/latest) and run it. It bundles everything required for playback, does not ask for administrator rights, and leaves your system `PATH` untouched.

> Starting with v0.1.2, Kino includes an in-app updater under **Settings → Updates**. If you are on v0.1.1 or earlier, install `Kino-0.1.5-setup.exe` manually once; later updates can be installed from inside the app.

### Build from Source

Clone the repository and build the release binary:

```bash
git clone https://github.com/PacostaStich/kino.git
cd kino
cargo build --release
```

Run Kino:

```bash
cargo run --release
```

Or pass one or more files, folders, or a playlist on launch:

```bash
kino path/to/video.mkv
kino path/to/track1.flac path/to/track2.flac
kino path/to/playlist.m3u8
```

### Desktop Installation (macOS & Linux)

On macOS, build a standalone `Kino.app` bundle and `.dmg` image with FFmpeg bundled inside:
```bash
cargo build --release
bash packaging/macos/package.sh
```

On Linux, install the binary, desktop entry, and app icon into `~/.local`:
```bash
cargo build --release
sh packaging/linux/install.sh
```

## Keyboard Shortcuts & Controls

All shortcuts below are defaults and can be customized in **Settings → Shortcuts**.

| Input | Action |
| :--- | :--- |
| `Space` | Play / Pause |
| `←` / `→` | Skip back / forward (configurable interval) |
| `↑` / `↓` | Volume up / down (`5%` step) |
| `M` | Mute / Unmute |
| `C` | Toggle subtitles on / off |
| `P` | Toggle playlist |
| `[` / `]` | Previous / next chapter |
| `A` | Cycle aspect ratio |
| `PageUp` / `PageDown` | Previous / next track in playlist |
| `F` | Toggle fullscreen |
| `O` | Open a media file or playlist |
| `,` | Open / close Settings |
| `Esc` | Close Settings / popup, or exit fullscreen |
| Scroll on mute icon | Adjust volume |
| Click on video | Play / Pause |
| Double-click on video | Toggle fullscreen |
| Drag & drop | Open dropped media files, folders, playlists, or subtitles |

## Settings Storage

Kino stores preferences as a JSON file at:

- Windows: `%APPDATA%\Kino\settings.json`
- macOS: `~/Library/Application Support/Kino/settings.json`
- Linux: `~/.config/kino/settings.json` (or `$XDG_CONFIG_HOME/kino/settings.json`)

## Known Limitations

- Direct zero-copy GPU video rendering is currently enabled on macOS and Linux (automatically falling back to memory transfer if the graphics driver does not support it). On Windows, hardware-decoded frames are transferred through memory before display for driver stability.

## Security

See [SECURITY.md](SECURITY.md) for supported versions and how to report a vulnerability.

## License

Released under the [MIT License](LICENSE), © 2026 [PacostaStich](https://github.com/PacostaStich).
