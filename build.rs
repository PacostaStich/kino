use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_ffmpeg_dir() -> PathBuf {
    if let Ok(dir) = env::var("FFMPEG_DIR") {
        let p = PathBuf::from(dir);
        if p.join("include").is_dir() && p.join("lib").is_dir() {
            return p;
        }
    }

    if let Ok(local_app_data) = env::var("LOCALAPPDATA") {
        let winget_pkgs = PathBuf::from(local_app_data)
            .join("Microsoft")
            .join("WinGet")
            .join("Packages");
        if let Ok(entries) = fs::read_dir(winget_pkgs) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with("Gyan.FFmpeg.Shared") {
                    if let Ok(subs) = fs::read_dir(entry.path()) {
                        for sub in subs.flatten() {
                            let p = sub.path();
                            if p.join("include").is_dir() && p.join("lib").is_dir() {
                                return p;
                            }
                        }
                    }
                }
            }
        }
    }

    panic!(
        "FFmpeg shared development libraries not found. Install Gyan.FFmpeg.Shared \
         (`winget install Gyan.FFmpeg.Shared`) or set FFMPEG_DIR to a folder containing include/ and lib/."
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
    println!("cargo:rerun-if-env-changed=FFMPEG_DIR");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let ffmpeg_dir = find_ffmpeg_dir();
    let include_dir = ffmpeg_dir.join("include");
    let lib_dir = ffmpeg_dir.join("lib");

    // 1. Compila src/ffmpeg_bridge.c in una libreria statica
    if target_env == "msvc" {
        let obj = out_dir.join("ffmpeg_bridge.obj");
        let lib = out_dir.join("kino_ffmpeg_bridge.lib");
        let status = Command::new("cl")
            .args(["/nologo", "/O2", "/c", "/MD"])
            .arg(format!("/I{}", include_dir.display()))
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
        let obj = out_dir.join("ffmpeg_bridge.o");
        let lib = out_dir.join("libkino_ffmpeg_bridge.a");
        let status = Command::new("gcc")
            .args(["-O2", "-c", "src/ffmpeg_bridge.c", "-I"])
            .arg(&include_dir)
            .args(["-o"])
            .arg(&obj)
            .status()
            .expect("failed to invoke gcc");
        assert!(status.success(), "gcc failed compiling ffmpeg_bridge.c");
        let status = Command::new("ar")
            .args(["rcs"])
            .arg(&lib)
            .arg(&obj)
            .status()
            .expect("failed to invoke ar");
        assert!(status.success(), "ar failed archiving ffmpeg_bridge");
    }

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=kino_ffmpeg_bridge");
    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    println!("cargo:rustc-link-lib=dylib=avformat");
    println!("cargo:rustc-link-lib=dylib=avcodec");
    println!("cargo:rustc-link-lib=dylib=avutil");
    println!("cargo:rustc-link-lib=dylib=swresample");
    println!("cargo:rustc-link-lib=dylib=swscale");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    copy_runtime_dlls(&ffmpeg_dir.join("bin"), &out_dir);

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
