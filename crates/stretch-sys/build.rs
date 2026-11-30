//! Builds Chippy's shim (shim.cpp) over Signalsmith Stretch, a header-only
//! library vendored in third_party/signalsmith-stretch.
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let src = manifest.join("../../third_party/signalsmith-stretch");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=shim.cpp");
    println!("cargo:rerun-if-changed={}", src.display());
    cc::Build::new()
        .cpp(true)
        .std("c++14")
        .include(&src)
        .warnings(false)
        .opt_level(3)
        .file(manifest.join("shim.cpp"))
        .compile("signalsmith-stretch");
}
