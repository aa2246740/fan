use std::{env, path::PathBuf, process::Command};

// Keep the AppKit view in its own static library. No Objective-C runtime
// initialization or font loading is performed by a CLI / helper invocation.
fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    println!("cargo:rerun-if-changed=native");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        arch => panic!("unsupported macOS target: {arch}"),
    };
    let mut archive = Command::new("xcrun");
    archive
        .args(["libtool", "-static", "-o"])
        .arg(out.join("libfbpanel.a"));
    for name in ["FBStage", "FBPanel"] {
        let object = out.join(format!("{name}.o"));
        let status = Command::new("xcrun")
            .args([
                "--sdk",
                "macosx",
                "clang",
                "-arch",
                arch,
                "-fobjc-arc",
                "-fblocks",
                "-mmacosx-version-min=13.0",
                "-Wall",
                "-Wextra",
                "-O2",
                "-c",
            ])
            .arg(format!("native/{name}.m"))
            .arg("-o")
            .arg(&object)
            .status()
            .expect("compile AppKit views");
        assert!(status.success(), "failed compiling {name}");
        archive.arg(object);
    }
    assert!(archive.status().expect("archive AppKit views").success());
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=fbpanel");
    for name in ["AppKit", "CoreText", "QuartzCore", "CoreGraphics"] {
        println!("cargo:rustc-link-lib=framework={name}");
    }
}
