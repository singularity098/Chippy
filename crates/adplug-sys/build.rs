//! Builds AdPlug and libbinio (its binary stream library) statically from
//! the vendored submodules, with Chippy's shim (shim.cpp), which gives
//! AdPlug its files from memory and plays through Nuked OPL3.
use std::path::{Path, PathBuf};

/// AdPlug's sources, less those for real hardware and disk capture (and
/// those built from a patched copy instead, [`PATCHES`]).
const SKIP: &[&str] = &["realopl.cpp", "analopl.cpp", "diskopl.cpp"];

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
    // PIS: the counts of patterns and instruments, the maps placing them
    // and the order list were used unchecked as indices into fixed arrays
    // (128 patterns, 32 map entries, 64 instruments). Kept within them.
    (
        "pis.cpp",
        "    pmodule->number_of_instruments = f->readInt(1);\n",
        "    pmodule->number_of_instruments = f->readInt(1);\n    if (pmodule->number_of_patterns > 128) pmodule->number_of_patterns = 128;\n    if (pmodule->number_of_instruments > 32) pmodule->number_of_instruments = 32;\n",
    ),
    (
        "pis.cpp",
        "        j = pmodule->pattern_map[i];\n",
        "        j = pmodule->pattern_map[i] & 127;\n",
    ),
    (
        "pis.cpp",
        "        j = pmodule->instrument_map[i];\n",
        "        j = pmodule->instrument_map[i] & 63;\n",
    ),
    (
        "pis.cpp",
        "        pattern_index = module.order[replay_state.position][v];\n",
        "        pattern_index = module.order[replay_state.position][v] & 127;\n",
    ),
    // HSP: the RLE loop read each pair's second byte past the end of a
    // file of odd length (found by fuzzing).
    (
        "hsp.cpp",
        "  for(i = 0, j = 0; i < filesize; j += cmp[i], i += 2) {",
        "  for(i = 0, j = 0; i + 1 < filesize; j += cmp[i], i += 2) {",
    ),
    // HERAD: the HSQ and SQX decompressors read past the end of the file
    // and wrote past the end of their output, or before its start through
    // a back-reference (found by fuzzing). Each loop now stops at the end
    // of either, and runs on copies padded for what one step can read or
    // write.
    (
        "herad.cpp",
        "\tsrc += 6;\n\twhile (true)\n\t{\n\t\t// get next bit of the queue\n",
        "\tsrc += 6;\n\twhile (src < data + size && dst < out + HERAD_MAX_SIZE)\n\t{\n\t\t// get next bit of the queue\n",
    ),
    (
        "herad.cpp",
        "\tuint8_t bit, bit_p;\n\twhile (true)\n\t{\n",
        "\tuint8_t bit, bit_p;\n\twhile (src < data + size && dst < out + HERAD_MAX_SIZE)\n\t{\n",
    ),
    (
        "herad.cpp",
        "bool CheradPlayer::load(",
        "// Runs `unpack` on `size` bytes at `data`, into `out` (HERAD_MAX_SIZE\n// bytes), on copies with room around them for one step past either end.\nstatic int herad_unpack(uint16_t (*unpack)(uint8_t *, int, uint8_t *), uint8_t *data, int size,\n                        uint8_t *out)\n{\n\tconst int margin = 0x10000;\n\tuint8_t *in = new uint8_t[size + 16]();\n\tuint8_t *buf = new uint8_t[margin + HERAD_MAX_SIZE + margin]();\n\tmemcpy(in, data, size);\n\tint n = unpack(in, size, buf + margin);\n\tif (n > HERAD_MAX_SIZE)\n\t\tn = HERAD_MAX_SIZE;\n\tmemcpy(out, buf + margin, HERAD_MAX_SIZE);\n\tdelete[] in;\n\tdelete[] buf;\n\treturn n;\n}\n\nbool CheradPlayer::load(",
    ),
    (
        "herad.cpp",
        "size = HSQ_decompress(data, size, out);",
        "size = herad_unpack(HSQ_decompress, data, size, out);",
    ),
    (
        "herad.cpp",
        "size = SQX_decompress(data, size, out);",
        "size = herad_unpack(SQX_decompress, data, size, out);",
    ),
    // Patterns: with 0 of them (a MAD file says so), the channels were
    // allocated but never freed, since freeing skips an empty set (found
    // by fuzzing). At least one empty pattern, row and channel is made.
    (
        "protrack.cpp",
        "  dealloc_patterns();\n\n  // set new number of tracks, rows and channels\n",
        "  dealloc_patterns();\n  if(!pats) pats = 1;\n  if(!rows) rows = 1;\n  if(!chans) chans = 1;\n\n  // set new number of tracks, rows and channels\n",
    ),
    // BAM: a song that jumps around with no wait between never left one
    // update (found by fuzzing): after 100000 commands without one, it is
    // taken to have ended. Commands near the end of the file read up to 11
    // bytes past it, so the song has room for them.
    // BAM: a note past the end of the 127-entry frequency table plays its
    // last entry (it was read from past the table).
    (
        "bam.cpp",
        "opl->write(0xa0 + c, freq[song[++pos]] & 255);\n\t\t\t\topl->write(0xb0 + c, (freq[song[pos]] >> 8) + 32);",
        "unsigned char n = song[++pos] > 126 ? 126 : song[pos];\n\t\t\t\topl->write(0xa0 + c, freq[n] & 255);\n\t\t\t\topl->write(0xb0 + c, (freq[n] >> 8) + 32);",
    ),
    (
        "bam.cpp",
        "\tsong = new unsigned char [size];\n",
        "\tsong = new unsigned char [size + 16]();\n",
    ),
    (
        "bam.cpp",
        "\twhile(song[pos] < 128) {\n",
        "\tunsigned long steps = 0;\n\twhile(pos < size && song[pos] < 128) {\n\t\tif(++steps > 100000) {\n\t\t\tsongend = true;\n\t\t\treturn false;\n\t\t}\n",
    ),
    (
        "bam.cpp",
        "\tif(song[pos] >= 128) {\t\t// wait\n",
        "\tif(pos < size && song[pos] >= 128) {\t\t// wait\n",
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
                && !PATCHES.iter().any(|(file, _, _)| *file == name)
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
    let mut patched_files: Vec<PathBuf> = PATCHES.iter().map(|(f, _, _)| patched.join(f)).collect();
    patched_files.dedup();
    std::fs::create_dir_all(&patched).unwrap();
    for (file, _, _) in PATCHES {
        let mut text = std::fs::read_to_string(adplug.join(file)).unwrap();
        for (_, find, put) in PATCHES.iter().filter(|(f, _, _)| f == file) {
            assert_eq!(
                text.matches(find).count(),
                1,
                "{file}: the text to patch isn't there once: {find}"
            );
            text = text.replacen(find, put, 1);
        }
        std::fs::write(patched.join(file), text).unwrap();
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
        .files(patched_files.iter())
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
