// ONNX Runtime's prebuilt library calls `__isPlatformVersionAtLeast` (Objective-C's `@available`),
// which lives in clang's runtime library. The packaged app's link does not bring that library in
// (the development host's does), so name it here.
use std::process::Command;

fn main() {
    let target = std::env::var("TARGET").unwrap_or_default();
    let lib = match std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default().as_str() {
        "macos" => "clang_rt.osx",
        "ios" if target.ends_with("-sim") || target.starts_with("x86_64") => "clang_rt.iossim",
        "ios" => "clang_rt.ios",
        _ => return,
    };
    let out = Command::new("xcrun").args(["clang", "--print-resource-dir"]).output().expect("xcrun clang (is Xcode installed?)");
    let dir = String::from_utf8(out.stdout).expect("clang's resource dir").trim().to_owned();
    println!("cargo:rustc-link-search=native={dir}/lib/darwin");
    // `-bundle`: handed to the final link as is (rustc cannot unpack this universal archive).
    println!("cargo:rustc-link-lib=static:-bundle={lib}");
    println!("cargo:rerun-if-changed=build.rs");
}
