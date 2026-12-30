fn main() {
    println!("cargo:rerun-if-changed=assets/uni-recorder.ico");
    println!("cargo:rerun-if-changed=assets/uni-recorder.rc");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rc = std::path::Path::new("assets/uni-recorder.rc");
    let obj = out.join("uni-recorder-icon.o");
    let windres = if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        "x86_64-w64-mingw32-windres"
    } else {
        "windres"
    };
    let status = std::process::Command::new(windres)
        .args(["-I", "assets"])
        .arg(rc)
        .arg(&obj)
        .status()
        .expect("failed to run windres");
    if !status.success() {
        panic!("windres failed");
    }
    println!("cargo:rustc-link-arg={}", obj.display());
}
