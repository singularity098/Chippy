//! Builds AdPlug and libbinio (its binary stream library) statically from
//! the vendored submodules, with Chippy's shim (shim.cpp), which gives
//! AdPlug its files from memory and plays through Nuked OPL3.
use std::path::{Path, PathBuf};

/// AdPlug's sources, less those for real hardware and disk capture (and
/// those built from a patched copy, [`PATCHES`]).
const SKIP: &[&str] = &["realopl.cpp", "analopl.cpp", "diskopl.cpp", "dmo.cpp"];

/// Fixes to AdPlug, built from a copy of the file: (file in `src/`, text
/// found once, text put in its place).
const PATCHES: &[(&str, &str, &str)] = &[
    // DMO: a file shorter than its header was taken (the header read from
    // what was left in the buffer) and then read past its end.
    (
        "dmo.cpp",
        "  long packed_length = fp.filesize(f);\n",
        "  long packed_length = fp.filesize(f);\n  if (packed_length < 16) { fp.close(f); return false; }\n",
    ),
];

fn sources(dir: &Path, exts: &[&str]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            p.extension()
                .is_some_and(|x| exts.contains(&x.to_string_lossy().as_ref()))
                && !SKIP.contains(&name.as_str())
        })
        .collect();
    v.sort();
    v
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let adplug = manifest.join("../../third_party/adplug/src");
    let binio = manifest.join("../../third_party/libbinio/src");
    for dir in [&adplug, &binio] {
        if !dir.exists() {
            panic!(
                "{} is missing: run `git submodule update --init --recursive`",
                dir.display()
            );
        }
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=shim.cpp");

    // The headers configure would make: binio.h (no iostreams, 64-bit
    // integers, IEEE floats through math.h) and AdPlug's version.h.
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("include");
    std::fs::create_dir_all(&out).unwrap();
    let binio_h = std::fs::read_to_string(binio.join("binio.h.in"))
        .unwrap()
        .replace("@ENABLE_STRING@", "1")
        .replace("@ENABLE_IOSTREAM@", "0")
        .replace("@ISO_STDLIB@", "1")
        .replace("@WITH_MATH@", "1")
        .replace("@TYPE_INT@", "long long")
        .replace("@TYPE_FLOAT@", "long double");
    std::fs::write(out.join("binio.h"), binio_h).unwrap();
    let version = std::fs::read_to_string(adplug.join("version.h.in"))
        .unwrap()
        .replace("@VERSION@", "2.4.1-beta");
    std::fs::write(out.join("version.h"), version).unwrap();
    let patched = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("patched");
    std::fs::create_dir_all(&patched).unwrap();
    for (file, find, put) in PATCHES {
        let text = std::fs::read_to_string(adplug.join(file)).unwrap();
        assert_eq!(
            text.matches(find).count(),
            1,
            "{file}: the text to patch isn't there once: {find}"
        );
        std::fs::write(patched.join(file), text.replacen(find, put, 1)).unwrap();
    }

    let target = std::env::var("TARGET").unwrap_or_default();
    let stricmp = if target.contains("windows") {
        "_stricmp"
    } else {
        "strcasecmp"
    };

    let mut c = cc::Build::new();
    c.include(&out)
        .include(&adplug)
        .warnings(false)
        .flag_if_supported("-w")
        .files(sources(&adplug, &["c"]));
    c.compile("adplug_c");

    let mut cpp = cc::Build::new();
    cpp.cpp(true)
        .include(&out)
        .include(&adplug)
        .include(&binio)
        .define("stricmp", stricmp)
        .warnings(false)
        .flag_if_supported("-w")
        .flag_if_supported("-std=c++17")
        .files(sources(&binio, &["cpp"]))
        .files(sources(&adplug, &["cpp"]))
        .files(PATCHES.iter().map(|(file, _, _)| patched.join(file)))
        .file(manifest.join("shim.cpp"));
    cpp.compile("adplug");

    if target.contains("apple") {
        println!("cargo:rustc-link-lib=c++");
    } else if target.contains("android") {
        println!("cargo:rustc-link-lib=c++_shared");
    } else if target.contains("windows-gnu") {
        // Linked statically by crates/chippy/build.rs.
    } else if !target.contains("msvc") {
        println!("cargo:rustc-link-lib=stdc++");
    }
}
