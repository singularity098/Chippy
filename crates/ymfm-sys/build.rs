//! Builds ymfm (Aaron Giles's Yamaha FM emulators) statically from the
//! vendored submodule, with Chippy's shim (shim.cpp).
use std::path::PathBuf;

const SOURCES: &[&str] = &[
    "ymfm_adpcm.cpp",
    "ymfm_misc.cpp",
    "ymfm_opl.cpp",
    "ymfm_opm.cpp",
    "ymfm_opn.cpp",
    "ymfm_ssg.cpp",
    "ymfm_pcm.cpp",
];

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let src = manifest.join("../../third_party/ymfm/src");
    if !src.exists() {
        panic!(
            "{} is missing: run `git submodule update --init --recursive`",
            src.display()
        );
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=shim.cpp");
    let mut b = cc::Build::new();
    b.cpp(true)
        .std("c++14")
        .include(&src)
        .warnings(false)
        .opt_level(3)
        .file(manifest.join("shim.cpp"));
    for s in SOURCES {
        b.file(src.join(s));
    }
    b.compile("ymfm");
}
