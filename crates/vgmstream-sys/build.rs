//! Builds libvgmstream statically from the vendored submodule, with
//! mpg123 (MPEG audio), libvorbis (Vorbis) and FFmpeg (Opus, ATRAC3/3plus,
//! XMA, WMA, AAC and more in game formats; also Ogg Opus files).
//!
//! With `CHIPPY_CODECS` set (always for Android, and for the Linux release
//! binary) they are the static libraries `packaging/build-codecs.sh` built
//! into that prefix, linked into the binary. Otherwise they come from the
//! system through pkg-config and are linked dynamically.
use std::path::{Path, PathBuf};

/// pkg-config modules vgmstream needs, and the CMake option each one enables.
const DEPS: &[(&str, &[&str])] = &[
    ("USE_MPEG", &["libmpg123"]),
    ("USE_VORBIS", &["vorbisfile", "vorbis", "ogg"]),
    (
        "USE_FFMPEG",
        &["libavformat", "libavcodec", "libavutil", "libswresample"],
    ),
];

/// Fixes to vgmstream: (file in `src/`, text found once, text put in its
/// place).
const PATCHES: &[(&str, &str, &str)] = &[
    // Headerless PS-ADPCM (.mib): counting the silent lines at each
    // channel's start, and the silence at the end, went on past the file's
    // ends while its reads (returning nothing) left the last silent line in
    // the buffer: a file of zeros never finished opening (found by fuzzing).
    (
        "meta/ps_headerless.c",
        "            readOffset+=interleave;\n        } while(!memcmp(testBuffer,mibBuffer,16));",
        "            readOffset+=interleave;\n        } while(readOffset < (off_t)fileLength && !memcmp(testBuffer,mibBuffer,16));",
    ),
    (
        "meta/ps_headerless.c",
        "            readOffset-=0x10;\n        } while(!memcmp(testBuffer,mibBuffer,16));",
        "            readOffset-=0x10;\n        } while(readOffset >= 0 && !memcmp(testBuffer,mibBuffer,16));",
    ),
];

/// A copy of vgmstream with [`PATCHES`] applied, in OUT_DIR. Only files
/// that differ are written, so CMake rebuilds only what changed.
fn patched_copy(root: &Path) -> PathBuf {
    let dst = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("vgmstream-src");
    sync_tree(root, &dst);
    let mut files: Vec<&str> = PATCHES.iter().map(|(f, _, _)| *f).collect();
    files.dedup();
    for file in files {
        let mut text = std::fs::read_to_string(root.join("src").join(file)).unwrap();
        for (_, find, put) in PATCHES.iter().filter(|(f, _, _)| *f == file) {
            assert_eq!(
                text.matches(find).count(),
                1,
                "{file}: the text to patch isn't there once: {find}"
            );
            text = text.replacen(find, put, 1);
        }
        write_if_changed(&dst.join("src").join(file), text.as_bytes());
    }
    // A CMake cache from a build of another source folder (the submodule
    // itself, before this copy) stops CMake: start that one afresh.
    let cache = dst.with_file_name("build").join("CMakeCache.txt");
    if let Ok(text) = std::fs::read_to_string(&cache) {
        let home = format!("CMAKE_HOME_DIRECTORY:INTERNAL={}", dst.display());
        if !text.lines().any(|l| l == home) {
            let _ = std::fs::remove_file(&cache);
        }
    }
    dst
}

fn sync_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_name() == ".git" {
            continue;
        }
        let dst = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            sync_tree(&e.path(), &dst);
        } else if !PATCHES
            .iter()
            .any(|(f, _, _)| e.path().ends_with(Path::new("src").join(f)))
        {
            write_if_changed(&dst, &std::fs::read(e.path()).unwrap());
        }
    }
}

fn write_if_changed(path: &Path, data: &[u8]) {
    if std::fs::read(path).ok().as_deref() != Some(data) {
        std::fs::write(path, data).unwrap();
    }
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../third_party/vgmstream");
    if !root.join("CMakeLists.txt").exists() {
        panic!("third_party/vgmstream is missing: run `git submodule update --init --recursive`");
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=ffshim.c");
    println!("cargo:rerun-if-changed={}", root.join("src").display());
    let root = &patched_copy(&root);
    println!("cargo:rerun-if-env-changed=CHIPPY_CODECS");

    if let Some(deps) = std::env::var_os("CHIPPY_CODECS").map(PathBuf::from) {
        build_static(root, &deps);
        return;
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        panic!("set CHIPPY_CODECS to the prefix packaging/build-codecs.sh built the codecs into");
    }

    // Find every library first so a missing one fails with a clear message
    // instead of silently building without the codec.
    let mut libs = Vec::new();
    for (_, modules) in DEPS {
        for m in *modules {
            match pkg_config::Config::new().cargo_metadata(false).probe(m) {
                Ok(lib) => libs.push(lib),
                Err(e) => panic!(
                    "vgmstream needs `{m}` (mpg123, libvorbis and FFmpeg development files).\n\
                     On Debian/Ubuntu: sudo apt install libmpg123-dev libvorbis-dev \
                     libavformat-dev libavcodec-dev libavutil-dev libswresample-dev\n{e}"
                ),
            }
        }
    }

    let dst = build(cmake::Config::new(root));
    // The library target is not installed; it is left in the build tree.
    println!(
        "cargo:rustc-link-search=native={}",
        dst.join("build/src").display()
    );
    println!("cargo:rustc-link-lib=static=vgmstream");
    let includes: Vec<PathBuf> = libs.iter().flat_map(|l| l.include_paths.clone()).collect();
    ffshim(&includes);
    // Its dependencies come after it on the link line.
    for lib in &libs {
        for p in &lib.link_paths {
            println!("cargo:rustc-link-search=native={}", p.display());
        }
        for l in &lib.libs {
            println!("cargo:rustc-link-lib={l}");
        }
    }
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.contains("msvc") {
        println!("cargo:rustc-link-lib=m");
    }
}

/// Chippy's own FFmpeg decoder (ffshim.c), for files vgmstream won't
/// open; linked before FFmpeg.
fn ffshim(includes: &[PathBuf]) {
    let mut b = cc::Build::new();
    b.file("ffshim.c").warnings(false).opt_level(2);
    for i in includes {
        b.include(i);
    }
    b.compile("chippy_ffshim");
}

/// Configures and builds the library target with every codec on.
fn build(mut cfg: cmake::Config) -> PathBuf {
    for (opt, _) in DEPS {
        cfg.define(opt, "ON");
    }
    // FFmpeg is opened through ffshim.c's wrapper, which keeps FFmpeg's
    // libgme demuxer out (see there).
    cfg.cflag("-Davformat_open_input=chippy_avformat_open_input");
    cfg.define("USE_CELT", "OFF")
        .define("USE_SPEEX", "OFF")
        .define("BUILD_STATIC", "OFF")
        .define("BUILD_CLI", "OFF")
        .define("BUILD_V123", "OFF")
        .define("BUILD_AUDACIOUS", "OFF")
        .define("BUILD_SHARED_LIBS", "OFF")
        .define("CMAKE_POSITION_INDEPENDENT_CODE", "ON")
        .profile("Release")
        .build_target("libvgmstream")
        .build()
}

/// The codecs are static libraries under `deps`; CMake (with the NDK's
/// toolchain for Android, which cmake-rs picks) and pkg-config look only
/// there.
fn build_static(root: &Path, deps: &Path) {
    let pc = deps.join("lib/pkgconfig");
    std::env::set_var("PKG_CONFIG_LIBDIR", &pc);
    std::env::set_var("PKG_CONFIG_PATH", &pc);
    std::env::remove_var("PKG_CONFIG_SYSROOT_DIR");
    let mut cfg = cmake::Config::new(root);
    cfg.define("CMAKE_FIND_ROOT_PATH", deps)
        .define("CMAKE_PREFIX_PATH", deps)
        .define("MPG123_DIR", deps)
        .define("CMAKE_FIND_ROOT_PATH_MODE_PACKAGE", "BOTH");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_ffmpeg(&mut cfg, deps);
    }
    let dst = build(cfg);
    println!(
        "cargo:rustc-link-search=native={}",
        dst.join("build/src").display()
    );
    println!(
        "cargo:rustc-link-search=native={}",
        deps.join("lib").display()
    );
    ffshim(&[deps.join("include")]);
    for l in [
        "vgmstream",
        "avformat",
        "avcodec",
        "swresample",
        "avutil",
        "mpg123",
        "vorbisfile",
        "vorbis",
        "ogg",
    ] {
        println!("cargo:rustc-link-lib=static={l}");
    }
    println!("cargo:rustc-link-lib=m");
}

/// vgmstream's CMake takes Windows to mean MSVC with its own prebuilt
/// DLLs: it skips pkg-config and would compile against its bundled (older)
/// FFmpeg headers. Handing it the FFmpeg built into `deps`, with the
/// versions it checks, makes it use that one, as on the other targets. (Its
/// bundled mpg123 and Vorbis headers are used everywhere, and match.)
fn windows_ffmpeg(cfg: &mut cmake::Config, deps: &Path) {
    let lib = deps.join("lib");
    let mut libs = Vec::new();
    for (var, name) in [
        ("AVCODEC", "avcodec"),
        ("AVFORMAT", "avformat"),
        ("AVUTIL", "avutil"),
        ("SWRESAMPLE", "swresample"),
    ] {
        let pc = lib.join(format!("pkgconfig/lib{name}.pc"));
        let text = std::fs::read_to_string(&pc)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", pc.display()));
        let version = text
            .lines()
            .find_map(|l| l.strip_prefix("Version:"))
            .unwrap_or_else(|| panic!("no Version in {}", pc.display()))
            .trim();
        cfg.define(format!("{var}_VERSION"), version);
        libs.push(lib.join(format!("lib{name}.a")).display().to_string());
    }
    cfg.define("FFMPEG_LIBRARIES", libs.join(";"))
        .define("FFMPEG_INCLUDE_DIRS", deps.join("include"));
}
