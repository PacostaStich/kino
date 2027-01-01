<p align="center">
  <img src="assets/kino-icon.png" alt="Kino logo" width="96" />
</p>

<h1 align="center">Kino</h1>

<p align="center">
  A desktop video and audio player written in Rust, backed by FFmpeg.
</p>

<p align="center">
  <a href="https://github.com/PacostaStich/kino/releases/tag/v0.1.6"><img alt="Release" src="https://img.shields.io/badge/release-v0.1.6-f2622a?style=flat-square" /></a>
  <a href="https://github.com/PacostaStich/kino/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/PacostaStich/kino/actions/workflows/ci.yml/badge.svg?branch=main" /></a>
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

- Plays local video and audio files in a single dark, frameless window with no extra helper programs launched in the background, keeping startup quick and memory usage low.
- Handles common formats through FFmpeg, including MP4, MKV, WebM, AVI, MOV, MP3, FLAC, and WAV, at native resolution (1440p, 4K, and ultrawide).
- Uses hardware video decoding and direct graphics-card rendering on Windows, macOS, and Linux when supported by the graphics driver, falls back automatically when needed, and lets you turn it on or off under **Settings → Playback**.
- Plays HDR videos (HDR10, HDR10+, HLG, and Dolby Vision) with automatic HDR-to-SDR tone mapping so colors and brightness look natural on standard screens, including in timeline previews and the blurred controls background. Shows an HDR badge in the top pill and lets you choose between **Auto**, **ACES**, **Soft**, and **Off** in the picture menu or under **Settings → Playback**.
- Remembers where you left off for videos longer than 15 minutes, letting you choose **Ask**, **Auto**, or **Off** under **Settings → Playback**.
- Lets you adjust audio and subtitle timing in real time to fix out-of-sync tracks, with on-screen feedback and quick reset from the menus or keyboard shortcuts.
- Hover over the progress bar to preview a frame from that timestamp without interrupting playback.
- Reads embedded chapters and shows them in the **Chapters** menu, with **Prev** / **Next** buttons and `[` / `]` shortcuts to jump between sections.
- Lets you adjust **Brightness** (`-50%` to `+50%`), **Contrast** (`50%` to `150%`), **Zoom** (`100%` to `500%`, also via `Ctrl` + scroll wheel with click-and-drag panning), and **Aspect ratio** (`Auto`, `16:9`, `4:3`, `21:9`, `1:1`, or `Stretch`) from the picture menu, and respects the display aspect ratio stored in the file.
- Loads embedded text, broadcast teletext, and image-based subtitles (Blu-ray PGS, DVD, and DVB tracks), plus external `.srt`, `.vtt`, `.ass`/`.ssa`, `.sup`, and `.idx` files. You can drop subtitle files onto the window and pick **Small**, **Normal**, or **Large** text under **Settings → Appearance**.
- Manages playlists natively: open multiple files, whole folders, or `.m3u`, `.m3u8`, and `.pls` playlists, reorder or remove tracks, toggle shuffle and repeat (off, repeat all, repeat one), and save the queue as `.m3u8`.
- Audio mode reads embedded title, artist, album, year, genre, track number, and cover art, then tints the animated background colors to match the cover.
- Works with system media controls on Windows, macOS, and Linux, showing track info and cover art on media keys, lock screens, and notification widgets.
- Controls playback speed from `0.5×` to `4.0×` while keeping pitch natural, and includes a 3-band equalizer for Bass, Mid, and Treble (`-12 dB` to `+12 dB`) with `Flat`, `Bass`, `Vocal`, and `Cinema` presets.
- Lets you step through video one frame at a time (backward with `,`, forward with `.`) and save a clean full-resolution PNG screenshot of the current frame without interface controls (`S`, saved in your `Pictures/Kino` folder).
- Includes a borderless floating **Mini Player** mode that stays on top of other windows while you work. Activate it from the controls bar, the top bar, or with `I`, drag anywhere on the video to move it, resize from any edge, and double-click or press `Esc` to return to the full window.
- Lets you rebind all 25 keyboard shortcuts under **Settings → Shortcuts**, including `Ctrl`, `Alt`, and `Shift` combinations (`Cmd` and `Option` on macOS). Assigning a key that is already in use clears the previous binding automatically. Right-click a shortcut to reset it, or click **Reset shortcuts** to restore defaults.
- Opens files, folders, playlists, and subtitles via drag and drop, the file picker, or command-line paths.
- Keeps the interface out of your way with translucent controls that blur the video behind them and hide after a delay you choose (`1.5s`, `2s`, `3.5s`, or `Off`). You can also scroll over the mute button to adjust volume; the icon shows the percentage while scrolling and fades back afterward.
- Saves preferences automatically: skip interval (`5s`, `10s`, `15s`, `30s`), loop, autoplay, resume playback, hardware acceleration, HDR tone mapping, default volume, frosted glass intensity, background blur, codec badges, center feedback icons, subtitle size, and shortcuts.
- Shows an error card if decoding fails instead of silently restarting the video when loop is turned on.
- Checks for new versions under **Settings → Credits**. On Windows and macOS it downloads and starts the installer; on Linux it opens the release page.
- Ships with high-DPI scaling, an app icon, and packaging scripts for Windows, macOS, and Linux.

## Benchmarks

Measured on a Windows 11 PC (RTX 3060, 32 GB RAM):

| Metric | Result |
| :--- | :--- |
| Startup time | ~38 ms |
| RAM usage (idle) | ~89 MB |
| RAM usage (1080p video) | ~143 MB |
| RAM usage (4K video) | ~414 MB |

> Numbers are medians from multiple runs on the same PC and may vary slightly depending on your computer and video file.

## Requirements

- Windows installer: everything needed for playback is included, so you do not need to install FFmpeg separately.
- Linux AppImage: a single downloadable file with the desktop entry and icon included. Make it executable and run it.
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

Download `Kino-0.1.6-setup.exe` (~40 MB) from the [latest release](https://github.com/PacostaStich/kino/releases/latest) and run it. It bundles everything required for playback, does not ask for administrator rights, and leaves your system `PATH` untouched.

> Starting with v0.1.2, Kino can check for updates under **Settings → Credits**. If you are on v0.1.1 or earlier, install `Kino-0.1.6-setup.exe` manually once; later updates can be installed from inside the app.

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

On macOS (Apple Silicon), download `Kino-0.1.6-macos-arm64.dmg` from the [latest release](https://github.com/PacostaStich/kino/releases/latest), open it, and drag Kino into your Applications folder. It includes FFmpeg, so no extra setup is needed.

To build from source on macOS (Intel or Apple Silicon) and package a standalone `Kino.app` and `.dmg`:
```bash
cargo build --release
bash packaging/macos/package.sh
```

On Linux, download `Kino-0.1.6-x86_64.AppImage` from the [latest release](https://github.com/PacostaStich/kino/releases/latest), make it executable, and run it:
```bash
chmod +x Kino-0.1.6-x86_64.AppImage
./Kino-0.1.6-x86_64.AppImage
```

To add Kino to your app menu and set it as your default media player (so you can open video and audio files directly instead of launching Kino first and picking them inside the app), integrate the AppImage with [AppImageLauncher](https://github.com/TheAssassin/AppImageLauncher).

You can also grab the `.tar.gz` archive from the same release, extract it, and install the binary, desktop entry, and icon into `~/.local`:
```bash
tar -xzf Kino-0.1.6-linux-x86_64.tar.gz
cd Kino-0.1.6
sh packaging/linux/install.sh ./kino
```

If you prefer building from source on Linux, you can install into `~/.local` or generate an AppImage locally:
```bash
cargo build --release
sh packaging/linux/install.sh
# or build an AppImage:
bash packaging/linux/appimage.sh
```

## Keyboard Shortcuts & Controls

All shortcuts below are defaults and can be customized in **Settings → Shortcuts**.

| Input | Action |
| :--- | :--- |
| `Space` | Play / Pause |
| `←` / `→` | Skip back / forward (configurable interval) |
| `,` / `.` | Step backward / forward one frame |
| `S` | Save a clean screenshot of the current video frame (without controls) |
| `↑` / `↓` | Volume up / down (`5%` step) |
| `M` | Mute / Unmute |
| `C` | Toggle subtitles on / off |
| `-` / `+` | Decrease / increase audio delay (`50 ms` step) |
| `Ctrl` + `-` / `Ctrl` + `+` | Decrease / increase subtitle delay (`50 ms` step) |
| `Backspace` | Reset audio and subtitle delay |
| `P` | Toggle playlist |
| `[` / `]` | Previous / next chapter |
| `A` | Cycle aspect ratio |
| `PageUp` / `PageDown` | Previous / next track in playlist |
| `F` | Toggle fullscreen |
| `I` | Toggle borderless mini player (always on top) |
| `O` | Open a media file or playlist |
| `Ctrl` + `,` | Open / close Settings (`⌘` + `,` on macOS) |
| `Esc` | Close Settings / popup, or exit fullscreen / mini player |
| `Ctrl` + scroll wheel | Zoom video in / out (`100%`–`500%`, drag to pan) |
| `Ctrl` + `0` / Middle-click | Reset video zoom to `100%` |
| Scroll on mute icon | Adjust volume |
| Click on video | Play / Pause |
| Double-click on video | Toggle fullscreen |
| Drag & drop | Open dropped media files, folders, playlists, or subtitles |

## Settings Storage

Kino stores preferences as a JSON file at:

- Windows: `%APPDATA%\Kino\settings.json`
- macOS: `~/Library/Application Support/Kino/settings.json`
- Linux: `~/.config/kino/settings.json` (or `$XDG_CONFIG_HOME/kino/settings.json`)

## Security

See [SECURITY.md](SECURITY.md) for supported versions and how to report a vulnerability.

## Contributors

Thanks to everyone who has helped improve Kino.

<a href="https://github.com/PacostaStich/kino/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=PacostaStich/kino" alt="Kino contributors" />
</a>

Want to contribute? Read [CONTRIBUTING.md](CONTRIBUTING.md), open an [issue](https://github.com/PacostaStich/kino/issues) to report a bug or suggest a feature, or submit a pull request.

## License

Released under the [MIT License](LICENSE), © 2027 [PacostaStich](https://github.com/PacostaStich).
