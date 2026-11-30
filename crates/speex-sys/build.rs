//! Compiles libspeex (floating point, no FFT: decoding needs none) from the
//! vendored submodule.
use std::path::PathBuf;

const SOURCES: &[&str] = &[
    "bits.c",
    "cb_search.c",
    "exc_10_16_table.c",
    "exc_10_32_table.c",
    "exc_20_32_table.c",
    "exc_5_256_table.c",
    "exc_5_64_table.c",
    "exc_8_128_table.c",
    "filters.c",
    "gain_table.c",
    "gain_table_lbr.c",
    "hexc_10_32_table.c",
    "hexc_table.c",
    "high_lsp_tables.c",
    "lpc.c",
    "lsp.c",
    "lsp_tables_nb.c",
    "ltp.c",
    "modes.c",
    "modes_wb.c",
    "nb_celp.c",
    "quant_lsp.c",
    "sb_celp.c",
    "speex.c",
    "speex_callbacks.c",
    "speex_header.c",
    "stereo.c",
    "vbr.c",
    "vq.c",
    "window.c",
];

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest.join("../../third_party/speex");
    let lib = root.join("libspeex");
    if !lib.join("speex.c").exists() {
        panic!("third_party/speex is missing: run `git submodule update --init --recursive`");
    }
    println!("cargo:rerun-if-changed=build.rs");
    // The header configure would write (speex_types.h includes it by its
    // bare name).
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(
        out.join("speex_config_types.h"),
        "#ifndef __SPEEX_TYPES_H__\n#define __SPEEX_TYPES_H__\n#include <stdint.h>\n\
         typedef int16_t spx_int16_t;\ntypedef uint16_t spx_uint16_t;\n\
         typedef int32_t spx_int32_t;\ntypedef uint32_t spx_uint32_t;\n#endif\n",
    )
    .unwrap();
    let mut b = cc::Build::new();
    b.include(&out)
        .include(root.join("include"))
        .include(&lib)
        .define("FLOATING_POINT", None)
        .define("USE_ALLOCA", None)
        .define("EXPORT", Some(""))
        .warnings(false)
        .opt_level(3);
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.contains("windows") {
        b.define("HAVE_ALLOCA_H", None);
    }
    for s in SOURCES {
        b.file(lib.join(s));
    }
    b.compile("speex");
}
