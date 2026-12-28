use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const FFMPEG_LIBS: [&str; 5] = [
    "avformat",
    "avcodec",
    "avutil",
    "swresample",
    "swscale",
];

struct FfmpegConfig {
    include_dirs: Vec<PathBuf>,
    lib_dirs: Vec<PathBuf>,
    libs: Vec<String>,
    runtime_bin_dir: Option<PathBuf>,
}

fn from_ffmpeg_dir(dir: PathBuf) -> FfmpegConfig {
    FfmpegConfig {
        include_dirs: vec![dir.join("include")],
        lib_dirs: vec![dir.join("lib")],
        libs: FFMPEG_LIBS.iter().map(|s| (*s).to_owned()).collect(),
        runtime_bin_dir: Some(dir.join("bin")),
    }
}

fn find_ffmpeg_via_pkg_config() -> Option<FfmpegConfig> {
    let pkg_config = env::var("PKG_CONFIG").unwrap_or_else(|_| "pkg-config".to_owned());
    let output = Command::new(&pkg_config)
        .args([
            "--cflags",
            "--libs",
            "libavformat",
            "libavcodec",
            "libavutil",
            "libswresample",
            "libswscale",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    let flags = String::from_utf8(output.stdout).ok()?;
    let mut include_dirs = Vec::new();
    let mut lib_dirs = Vec::new();
    let mut libs = Vec::new();

    for token in flags.split_whitespace() {
        if let Some(dir) = token.strip_prefix("-I") {
            let p = PathBuf::from(dir);
            if !dir.is_empty() && !include_dirs.contains(&p) {
                include_dirs.push(p);
            }
        } else if let Some(dir) = token.strip_prefix("-L") {
            let p = PathBuf::from(dir);
            if !dir.is_empty() && !lib_dirs.contains(&p) {
                lib_dirs.push(p);
            }
        } else if let Some(lib) = token.strip_prefix("-l") {
            let name = lib.to_owned();
            if !name.is_empty() && !libs.contains(&name) {
                libs.push(name);
            }
        }
    }

    if libs.is_empty() {
        libs = FFMPEG_LIBS.iter().map(|s| (*s).to_owned()).collect();
    }

    Some(FfmpegConfig {
        include_dirs,
        lib_dirs,
        libs,
        runtime_bin_dir: None,
    })
}

fn find_ffmpeg_unix_fallback(target_os: &str) -> Option<FfmpegConfig> {
    let prefixes: &[&str] = if target_os == "macos" {
        &[
            "/opt/homebrew",
            "/opt/homebrew/opt/ffmpeg",
            "/usr/local",
            "/usr/local/opt/ffmpeg",
        ]
    } else {
        &["/usr", "/usr/local"]
    };

    let lib_subdirs: &[&str] = if target_os == "macos" {
        &["lib"]
    } else {
        &[
            "lib/x86_64-linux-gnu",
            "lib/aarch64-linux-gnu",
            "lib64",
            "lib",
        ]
    };

    for prefix in prefixes {
        let root = Path::new(prefix);
        let inc = root.join("include");
        if !inc.join("libavformat").join("avformat.h").is_file() {
            continue;
        }
        let lib_dir = lib_subdirs
            .iter()
            .map(|sub| root.join(sub))
            .find(|d| d.is_dir());
        if let Some(lib_dir) = lib_dir {
            return Some(FfmpegConfig {
                include_dirs: vec![inc],
                lib_dirs: vec![lib_dir],
                libs: FFMPEG_LIBS.iter().map(|s| (*s).to_owned()).collect(),
                runtime_bin_dir: None,
            });
        }
    }
    None
}

fn find_ffmpeg_windows_winget() -> Option<PathBuf> {
    let local_app_data = env::var("LOCALAPPDATA").ok()?;
    let winget_pkgs = PathBuf::from(local_app_data)
        .join("Microsoft")
        .join("WinGet")
        .join("Packages");
    let entries = fs::read_dir(winget_pkgs).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("Gyan.FFmpeg.Shared") {
            if let Ok(subs) = fs::read_dir(entry.path()) {
                for sub in subs.flatten() {
                    let p = sub.path();
                    if p.join("include").is_dir() && p.join("lib").is_dir() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

fn find_ffmpeg(target_os: &str) -> FfmpegConfig {
    if let Ok(dir) = env::var("FFMPEG_DIR") {
        let p = PathBuf::from(dir);
        if p.join("include").is_dir() && p.join("lib").is_dir() {
            return from_ffmpeg_dir(p);
        }
    }

    if target_os == "windows" {
        if let Some(p) = find_ffmpeg_windows_winget() {
            return from_ffmpeg_dir(p);
        }
        panic!(
            "FFmpeg shared development libraries not found. Install Gyan.FFmpeg.Shared \
             (`winget install Gyan.FFmpeg.Shared`) or set FFMPEG_DIR to a folder containing include/ and lib/."
        );
    }

    if let Some(cfg) = find_ffmpeg_via_pkg_config() {
        return cfg;
    }

    if let Some(cfg) = find_ffmpeg_unix_fallback(target_os) {
        return cfg;
    }

    if target_os == "macos" {
        panic!(
            "FFmpeg development libraries not found. Install them with Homebrew \
             (`brew install ffmpeg pkg-config`) or set FFMPEG_DIR to a folder containing include/ and lib/."
        );
    }

    panic!(
        "FFmpeg development libraries not found. Install the FFmpeg dev packages \
         (e.g. `sudo apt install libavformat-dev libavcodec-dev libavutil-dev libswresample-dev libswscale-dev pkg-config`) \
         or set FFMPEG_DIR to a folder containing include/ and lib/."
    );
}

fn link_or_copy(src: &Path, dst: &Path) {
    let should_update = match (fs::metadata(src), fs::metadata(dst)) {
        (Ok(s), Ok(d)) => s.len() != d.len(),
        (Ok(_), Err(_)) => true,
        _ => false,
    };
    if !should_update {
        return;
    }
    let _ = fs::remove_file(dst);
    if fs::hard_link(src, dst).is_err() {
        let _ = fs::copy(src, dst);
    }
}

fn copy_runtime_dlls(ffmpeg_bin: &Path, out_dir: &Path) {
    let Ok(entries) = fs::read_dir(ffmpeg_bin) else {
        return;
    };
    let prefixes = [
        "avcodec-",
        "avformat-",
        "avutil-",
        "swresample-",
        "swscale-",
    ];
    let mut targets = vec![out_dir.to_path_buf()];
    let profile = env::var("PROFILE").unwrap_or_default();
    if let Some(target_profile_dir) = out_dir
        .ancestors()
        .find(|p| p.file_name().and_then(|n| n.to_str()) == Some(profile.as_str()))
    {
        targets.push(target_profile_dir.to_path_buf());
        let deps = target_profile_dir.join("deps");
        if deps.is_dir() {
            targets.push(deps);
        }
    }
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.ends_with(".dll") && prefixes.iter().any(|p| name_str.starts_with(p)) {
            for dir in &targets {
                link_or_copy(&entry.path(), &dir.join(&name));
            }
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=assets/kino.rc");
    println!("cargo:rerun-if-changed=assets/kino-icon.ico");
    println!("cargo:rerun-if-changed=assets/kino.manifest");
    println!("cargo:rerun-if-changed=src/ffmpeg_bridge.c");
    println!("cargo:rerun-if-changed=src/shaders/d3d11_yuv_hdr_ps.h");
    println!("cargo:rerun-if-env-changed=FFMPEG_DIR");
    println!("cargo:rerun-if-env-changed=PKG_CONFIG");
    println!("cargo:rerun-if-env-changed=PKG_CONFIG_PATH");
    println!("cargo:rerun-if-env-changed=CC");
    println!("cargo:rerun-if-env-changed=AR");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let ffmpeg = find_ffmpeg(&target_os);

    // 1. Compila src/ffmpeg_bridge.c in una libreria statica
    if target_env == "msvc" {
        let obj = out_dir.join("ffmpeg_bridge.obj");
        let lib = out_dir.join("kino_ffmpeg_bridge.lib");
        let mut cmd = Command::new("cl");
        cmd.args(["/nologo", "/O2", "/c", "/MD"]);
        for inc in &ffmpeg.include_dirs {
            cmd.arg(format!("/I{}", inc.display()));
        }
        let status = cmd
            .arg(format!("/Fo{}", obj.display()))
            .arg("src/ffmpeg_bridge.c")
            .status()
            .expect("failed to invoke cl.exe");
        assert!(status.success(), "cl.exe failed compiling ffmpeg_bridge.c");
        let status = Command::new("lib")
            .args(["/nologo"])
            .arg(format!("/OUT:{}", lib.display()))
            .arg(&obj)
            .status()
            .expect("failed to invoke lib.exe");
        assert!(status.success(), "lib.exe failed archiving ffmpeg_bridge");
    } else {
        let cc = env::var("CC").unwrap_or_else(|_| {
            if target_os == "windows" {
                "gcc".to_owned()
            } else {
                "cc".to_owned()
            }
        });
        let ar = env::var("AR").unwrap_or_else(|_| "ar".to_owned());
        let obj = out_dir.join("ffmpeg_bridge.o");
        let lib = out_dir.join("libkino_ffmpeg_bridge.a");

        let mut cmd = Command::new(&cc);
        cmd.args(["-O2", "-c"]);
        if target_os != "windows" {
            cmd.arg("-fPIC");
        }
        cmd.arg("src/ffmpeg_bridge.c");
        for inc in &ffmpeg.include_dirs {
            cmd.arg("-I").arg(inc);
        }
        let status = cmd
            .arg("-o")
            .arg(&obj)
            .status()
            .unwrap_or_else(|e| panic!("failed to invoke C compiler `{cc}`: {e}"));
        assert!(status.success(), "{cc} failed compiling ffmpeg_bridge.c");

        let status = Command::new(&ar)
            .args(["rcs"])
            .arg(&lib)
            .arg(&obj)
            .status()
            .unwrap_or_else(|e| panic!("failed to invoke archiver `{ar}`: {e}"));
        assert!(status.success(), "{ar} failed archiving ffmpeg_bridge");
    }

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=kino_ffmpeg_bridge");
    for lib_dir in &ffmpeg.lib_dirs {
        println!("cargo:rustc-link-search=native={}", lib_dir.display());
    }
    for lib in &ffmpeg.libs {
        println!("cargo:rustc-link-lib=dylib={lib}");
    }
    if target_os == "macos" {
        println!("cargo:rustc-link-lib=framework=CoreVideo");
        println!("cargo:rustc-link-lib=framework=IOSurface");
        println!("cargo:rustc-link-lib=framework=OpenGL");
    } else if target_os == "linux" {
        println!("cargo:rustc-link-lib=pthread");
        println!("cargo:rustc-link-lib=dl");
        println!("cargo:rustc-link-lib=m");
    }

    if target_os != "windows" {
        return;
    }

    if let Some(bin_dir) = &ffmpeg.runtime_bin_dir {
        copy_runtime_dlls(bin_dir, &out_dir);
    }

    if target_env == "gnu" {
        let obj = out_dir.join("kino_res.o");
        let status = Command::new("windres")
            .args(["-I", "assets", "assets/kino.rc", "-O", "coff", "-o"])
            .arg(&obj)
            .status()
            .expect("failed to invoke windres");
        assert!(status.success(), "windres failed");
        println!("cargo:rustc-link-arg-bins={}", obj.display());
    } else {
        let res = out_dir.join("kino.res");
        let status = Command::new("rc")
            .args(["/i", "assets", "/fo"])
            .arg(&res)
            .arg("assets/kino.rc")
            .status()
            .expect("failed to invoke rc");
        assert!(status.success(), "rc failed");
        println!("cargo:rustc-link-arg-bins={}", res.display());
    }
}
