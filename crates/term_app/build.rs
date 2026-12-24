use std::{env, path::PathBuf, process::Command};

fn run(command: &mut Command) {
    let status = command
        .status()
        .unwrap_or_else(|err| panic!("failed to run {command:?}: {err}"));
    assert!(status.success(), "{command:?} exited with {status}");
}

fn main() {
    const SOURCE: &str = "src/abkit/surface.m";
    println!("cargo:rerun-if-changed={SOURCE}");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }

    let (arch, default_min) = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => ("arm64", "11.0"),
        Ok("x86_64") => ("x86_64", "10.12"),
        other => panic!("unsupported macOS architecture: {other:?}"),
    };
    println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    let min = env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| default_min.into());
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let object = out.join("abkit_surface.o");
    run(Command::new("xcrun")
        .args(["--sdk", "macosx", "clang", "-arch", arch])
        .arg(format!("-mmacosx-version-min={min}"))
        .args(["-fobjc-arc", "-O2", "-c", SOURCE, "-o"])
        .arg(&object));
    run(Command::new("xcrun")
        .args(["--sdk", "macosx", "ar", "crs"])
        .arg(out.join("libabkit_surface.a"))
        .arg(object));

    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=abkit_surface");
    println!("cargo:rustc-link-lib=bsm");
    for framework in ["AppKit", "IOSurface", "QuartzCore"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
