use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const MAX_VIDEO_WIDTH: u32 = 1920;

#[derive(Debug, Clone)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub output_width: u32,
    pub output_height: u32,
    pub fps: f64,
    pub codec_name: String,
    pub needs_scale: bool,
}

#[derive(Debug, Clone)]
pub struct AudioInfo {
    pub codec_name: String,
    pub sample_rate: u32,
    pub channels: u16,
}

#[derive(Debug, Clone)]
pub struct MediaInfo {
    pub path: PathBuf,
    pub duration_secs: Option<f64>,
    pub format_name: String,
    pub video: Option<VideoInfo>,
    pub audio: Option<AudioInfo>,
}

impl MediaInfo {
    pub fn display_name(&self) -> String {
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Unknown file")
            .to_string()
    }
}

/// Crea un `Command` preferendo eventuali binari accanto a `kino.exe` e
/// nascondendo la finestra console su Windows.
pub fn hidden_command(program: &str) -> Command {
    let mut cmd = Command::new(resolve_program(program));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn resolve_program(program: &str) -> PathBuf {
    let name = if cfg!(windows) && !program.ends_with(".exe") {
        format!("{program}.exe")
    } else {
        program.to_string()
    };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let bundled = dir.join(&name);
            if bundled.is_file() {
                return bundled;
            }
        }
    }
    PathBuf::from(program)
}

pub fn probe_media(path: &Path) -> Result<MediaInfo, String> {
    if !path.exists() {
        return Err(format!("File not found: {}", path.display()));
    }

    let output = hidden_command("ffprobe")
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| {
            format!("Failed to launch ffprobe (make sure FFmpeg is in PATH): {e}")
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "ffprobe could not read the file ({}): {}",
            output.status,
            stderr.trim()
        ));
    }

    let json = String::from_utf8_lossy(&output.stdout);
    parse_ffprobe_json(path, &json)
}

#[derive(Deserialize)]
struct FfprobeOutput {
    #[serde(default)]
    streams: Vec<FfprobeStream>,
    format: Option<FfprobeFormat>,
}

#[derive(Deserialize)]
struct FfprobeFormat {
    format_name: Option<String>,
    duration: Option<String>,
}

#[derive(Deserialize)]
struct FfprobeStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    r_frame_rate: Option<String>,
    avg_frame_rate: Option<String>,
    sample_rate: Option<String>,
    channels: Option<u16>,
    disposition: Option<FfprobeDisposition>,
}

#[derive(Deserialize)]
struct FfprobeDisposition {
    #[serde(default)]
    attached_pic: i32,
}

pub fn parse_ffprobe_json(path: &Path, json: &str) -> Result<MediaInfo, String> {
    let parsed: FfprobeOutput =
        serde_json::from_str(json).map_err(|e| format!("Invalid ffprobe output: {e}"))?;

    let mut video: Option<VideoInfo> = None;
    let mut audio: Option<AudioInfo> = None;

    for s in parsed.streams {
        match s.codec_type.as_deref() {
            Some("video") if video.is_none() => {
                // Ignora le copertine statiche incorporate nei file audio (es. MP3/FLAC)
                let is_cover = s.disposition.as_ref().is_some_and(|d| d.attached_pic == 1);
                if is_cover {
                    continue;
                }
                let (Some(w), Some(h)) = (s.width, s.height) else {
                    continue;
                };
                if w == 0 || h == 0 {
                    continue;
                }
                let fps = parse_fps(s.avg_frame_rate.as_deref())
                    .or_else(|| parse_fps(s.r_frame_rate.as_deref()))
                    .unwrap_or(30.0);
                let (output_width, output_height, needs_scale) = compute_scaled_dimensions(w, h);

                video = Some(VideoInfo {
                    width: w,
                    height: h,
                    output_width,
                    output_height,
                    fps,
                    codec_name: s.codec_name.unwrap_or_else(|| "unknown".into()),
                    needs_scale,
                });
            }
            Some("audio") if audio.is_none() => {
                let sample_rate = s
                    .sample_rate
                    .as_deref()
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(48_000);
                let channels = s.channels.unwrap_or(2).max(1);
                audio = Some(AudioInfo {
                    codec_name: s.codec_name.unwrap_or_else(|| "unknown".into()),
                    sample_rate,
                    channels,
                });
            }
            _ => {}
        }
    }

    if video.is_none() && audio.is_none() {
        return Err("No playable audio or video track found in this file.".into());
    }

    let duration_secs = parsed
        .format
        .as_ref()
        .and_then(|f| f.duration.as_deref())
        .and_then(|d| d.parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d > 0.0);

    let format_name = parsed
        .format
        .and_then(|f| f.format_name)
        .unwrap_or_else(|| "unknown".into());

    Ok(MediaInfo {
        path: path.to_path_buf(),
        duration_secs,
        format_name,
        video,
        audio,
    })
}

fn compute_scaled_dimensions(width: u32, height: u32) -> (u32, u32, bool) {
    if width <= MAX_VIDEO_WIDTH {
        return (width, height, false);
    }
    // Stessa formula di ffmpeg scale=1920:-2 (altezza pari)
    let scaled_h = ((height as f64) * (MAX_VIDEO_WIDTH as f64) / (width as f64)).round() as u32;
    let even_h = ((scaled_h + 1) / 2) * 2;
    (MAX_VIDEO_WIDTH, even_h.max(2), true)
}

fn parse_fps(raw: Option<&str>) -> Option<f64> {
    let raw = raw?.trim();
    if raw.is_empty() || raw == "0/0" {
        return None;
    }
    let fps = if let Some((num, den)) = raw.split_once('/') {
        let n: f64 = num.parse().ok()?;
        let d: f64 = den.parse().ok()?;
        if d <= 0.0 {
            return None;
        }
        n / d
    } else {
        raw.parse().ok()?
    };
    if fps.is_finite() && (1.0..=240.0).contains(&fps) {
        Some(fps)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_video_and_audio_streams() {
        let json = r#"{
            "streams": [
                {"codec_type": "video", "codec_name": "h264", "width": 3840, "height": 2160, "avg_frame_rate": "60000/1001"},
                {"codec_type": "audio", "codec_name": "aac", "sample_rate": "48000", "channels": 2}
            ],
            "format": {"format_name": "matroska,webm", "duration": "123.45"}
        }"#;
        let info = parse_ffprobe_json(Path::new("demo.mkv"), json).unwrap();
        assert_eq!(info.duration_secs, Some(123.45));
        let v = info.video.unwrap();
        assert_eq!((v.width, v.height), (3840, 2160));
        assert_eq!((v.output_width, v.output_height), (1920, 1080));
        assert!(v.needs_scale);
        assert!((v.fps - 59.94).abs() < 0.05);
        let a = info.audio.unwrap();
        assert_eq!(a.codec_name, "aac");
        assert_eq!(a.sample_rate, 48000);
        assert_eq!(a.channels, 2);
    }

    #[test]
    fn ignores_attached_pic_in_audio_files() {
        let json = r#"{
            "streams": [
                {"codec_type": "audio", "codec_name": "mp3", "sample_rate": "44100", "channels": 2},
                {"codec_type": "video", "codec_name": "mjpeg", "width": 500, "height": 500, "disposition": {"attached_pic": 1}}
            ],
            "format": {"format_name": "mp3", "duration": "210.0"}
        }"#;
        let info = parse_ffprobe_json(Path::new("song.mp3"), json).unwrap();
        assert!(info.video.is_none());
        assert!(info.audio.is_some());
    }

    #[test]
    fn rejects_empty_streams() {
        let json = r#"{"streams": [], "format": {"format_name": "bin"}}"#;
        assert!(parse_ffprobe_json(Path::new("empty.bin"), json).is_err());
    }

    #[test]
    fn resolves_program_falls_back_when_not_bundled() {
        assert_eq!(
            resolve_program("definitely_not_bundled_kino_tool"),
            PathBuf::from("definitely_not_bundled_kino_tool")
        );
    }
}
