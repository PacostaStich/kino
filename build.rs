use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/kino.rc");
    println!("cargo:rerun-if-changed=assets/kino-icon.ico");
    println!("cargo:rerun-if-changed=assets/kino.manifest");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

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
