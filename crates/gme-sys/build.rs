//! Builds libgme statically from the vendored submodule. Compressed VGZ files
//! are inflated in Rust, so libgme is built without zlib.
//!
//! The submodule is built from a copy with a few lines added ([`PATCHES`]):
//! hook calls for the register writes libgme has no hook points for, so
//! Chippy can see the notes of AY tunes, KSS's SCC and FM, and NSF
//! cartridge sound chips.
use std::path::{Path, PathBuf};

/// (file in `gme/`, text found once, text put in its place).
const PATCHES: &[(&str, &str, &str)] = &[
    // The end of each block of emulation, so a write's time within its
    // block (below) can be placed in the tune.
    (
        "Classic_Emu.cpp",
        "\t\t\tRETURN_ERR( run_clocks( clocks_emulated, msec ) );",
        "\t\t\tRETURN_ERR( run_clocks( clocks_emulated, msec ) );\n\t\t\tGME_BLOCK_HOOK( clocks_emulated, clock_rate_ );",
    ),
    // The APU writes libgme already hooks, given their time.
    (
        "Hes_Emu.cpp",
        "GME_APU_HOOK( this, addr - apu.start_addr, data );",
        "GME_APU_HOOK_T( time(), addr - apu.start_addr, data );",
    ),
    (
        "gb_cpu_io.h",
        "GME_APU_HOOK( this, addr - Gb_Apu::start_addr, data );",
        "GME_APU_HOOK_T( clock(), addr - Gb_Apu::start_addr, data );",
    ),
    (
        "Sap_Emu.cpp",
        "GME_APU_HOOK( this, addr - Sap_Apu::start_addr, data );",
        "GME_APU_HOOK_T( time() & time_mask, addr - Sap_Apu::start_addr, data );",
    ),
    (
        "nes_cpu_io.h",
        "GME_APU_HOOK( this, addr - Nes_Apu::start_addr, data );",
        "GME_APU_HOOK_T( cpu::time(), addr - Nes_Apu::start_addr, data );",
    ),
    // And the calls of an NSF's play routine: a program that plays PCM
    // itself is still busy when the next is due, and misses it.
    (
        "Nsf_Emu.cpp",
        "GME_FRAME_HOOK( this );",
        "GME_FRAME_HOOK_T( time() );",
    ),
    (
        "Sap_Emu.cpp",
        "GME_APU_HOOK( this, addr - 0x10 - Sap_Apu::start_addr + 10, data );",
        "GME_APU_HOOK_T( time() & time_mask, addr - 0x10 - Sap_Apu::start_addr + 10, data );",
    ),
    (
        "Kss_Emu.cpp",
        "GME_APU_HOOK( &emu, emu.ay_latch, data );",
        "GME_APU_HOOK_T( time, emu.ay_latch, data );",
    ),
    (
        "Kss_Emu.cpp",
        "GME_APU_HOOK( &emu, 16, data );",
        "GME_APU_HOOK_T( time, 16, data );",
    ),
    // AY: the Spectrum's and the Amstrad CPC's AY writes (the CPC's with
    // bit 8 set, as its AY runs at another clock).
    (
        "Ay_Emu.cpp",
        "\t\t\tspectrum_mode = true;\n\t\t\tapu.write( time, apu_addr, data );",
        "\t\t\tspectrum_mode = true;\n\t\t\tGME_APU_HOOK_T( time, apu_addr, data );\n\t\t\tapu.write( time, apu_addr, data );",
    ),
    (
        "Ay_Emu.cpp",
        "\t\t\t\tapu.write( time, apu_addr, cpc_latch );",
        "\t\t\t\tGME_APU_HOOK_T( time, apu_addr | 0x100, cpc_latch );\n\t\t\t\tapu.write( time, apu_addr, cpc_latch );",
    ),
    // KSS: Konami SCC writes (0x100 + register), and every OUT (the port),
    // which includes the FM chips libgme doesn't play.
    (
        "Kss_Emu.cpp",
        "\t\tscc.write( time(), scc_addr, data );",
        "\t\tGME_OTHER_HOOK( time(), 0x100 + scc_addr, data );\n\t\tscc.write( time(), scc_addr, data );",
    ),
    (
        "Kss_Emu.cpp",
        "\tdata &= 0xFF;\n\tKss_Emu& emu = STATIC_CAST(Kss_Emu&,*cpu);",
        "\tdata &= 0xFF;\n\tGME_OTHER_HOOK( time, addr & 0xFF, data );\n\tKss_Emu& emu = STATIC_CAST(Kss_Emu&,*cpu);",
    ),
    // NSF: writes outside the 2A03 (the cartridge sound chips), by address.
    (
        "Nsf_Emu.cpp",
        "void Nsf_Emu::cpu_write_misc( nes_addr_t addr, int data )\n{",
        "void Nsf_Emu::cpu_write_misc( nes_addr_t addr, int data )\n{\n\tGME_OTHER_HOOK( time(), addr, data );",
    ),
    // NSF: the bytes the DMC fetches, for ripping DPCM samples.
    (
        "Nsf_Emu.cpp",
        "\treturn *((Nsf_Emu*) emu)->cpu::get_code( addr );",
        "\tint data = *((Nsf_Emu*) emu)->cpu::get_code( addr );\n\tGME_DMC_READ_HOOK( addr, data );\n\treturn data;",
    ),
    // An NSF can claim every expansion chip at once (29 voices), but the
    // voice types stop at 16: muting voices read past their end. Types for
    // all of them.
    (
        "Nsf_Emu.cpp",
        "\t\twave_type  |10, wave_type  |11, wave_type |12, wave_type |13\n",
        "\t\twave_type  |10, wave_type  |11, wave_type |12, wave_type |13,\n\t\twave_type  |14, wave_type  |15, wave_type |16, wave_type |17,\n\t\twave_type  |18, wave_type  |19, wave_type |20, wave_type |21,\n\t\twave_type  |22, wave_type  |23, wave_type |24, wave_type |25,\n\t\twave_type  |26, wave_type  |27, wave_type |28, wave_type |29\n",
    ),
    // GBS: code running off the top of memory (0xFFFF) went on past the
    // CPU's page table instead of wrapping to 0, as a Game Boy's does.
    (
        "Gb_Cpu.cpp",
        "\tuint8_t const* instr = s.code_map [pc >> page_shift];",
        "\tpc &= 0xFFFF;\n\tuint8_t const* instr = s.code_map [pc >> page_shift];",
    ),
    // VGM: a chip clock of only its flag bits (dual chip, variant) passed
    // as a chip there, and was 0 once they were taken off: the YM2612's
    // set-up divided by it. The flags come off first. And FM clocks far
    // above any real chip's (under 8 MHz) are refused: the emulators run
    // that many cycles a sample, so a second of sound took many seconds.
    (
        "Vgm_Emu.cpp",
        "\tuses_fm = false;\n\n\tfm_rate",
        "\tym2612_rate &= ~0xC0000000;\n\tym2413_rate &= ~0xC0000000;\n\tif ( ym2612_rate > 16000000 || ym2413_rate > 16000000 )\n\t\treturn \"VGM sound chip clock out of range\";\n\tuses_fm = false;\n\n\tfm_rate",
    ),
    // An AY file's song, author and comment end at the end of the file:
    // libgme read on past it when a string had no terminator.
    (
        "Ay_Emu.cpp",
        "static void copy_ay_fields( Ay_Emu::file_t const& file, track_info_t* out, int track )\n{\n\tGme_File::copy_field_( out->song, (char const*) get_data( file, file.tracks + track * 4, 1 ) );",
        "// Chippy: a field stops at the end of the file (it read past it).\nstatic void copy_ay_field( Ay_Emu::file_t const& file, char* out, byte const* in )\n{\n\tif ( in )\n\t\tGme_File::copy_field_( out, (char const*) in, (int) (file.end - in) );\n}\n\nstatic void copy_ay_fields( Ay_Emu::file_t const& file, track_info_t* out, int track )\n{\n\tcopy_ay_field( file, out->song, get_data( file, file.tracks + track * 4, 1 ) );",
    ),
    (
        "Ay_Emu.cpp",
        "\tGme_File::copy_field_( out->author,  (char const*) get_data( file, file.header->author, 1 ) );\n\tGme_File::copy_field_( out->comment, (char const*) get_data( file, file.header->comment, 1 ) );",
        "\tcopy_ay_field( file, out->author, get_data( file, file.header->author, 1 ) );\n\tcopy_ay_field( file, out->comment, get_data( file, file.header->comment, 1 ) );",
    ),
    // An NSF's play routine runs at most every 250 µs (4 kHz, far above any
    // real rip's rate): a header asking for one every few microseconds made
    // a second of sound take minutes (found by fuzzing).
    (
        "Nsf_Emu.cpp",
        "\tif ( !playback_rate )\n\t\tplayback_rate = standard_rate;\n",
        "\tif ( !playback_rate )\n\t\tplayback_rate = standard_rate;\n\tif ( playback_rate < 250 )\n\t\tplayback_rate = 250;\n",
    ),
    // A CPU that halts (a JAM opcode) many times in one block stays halted
    // until the next play call: libgme skipped the byte and ran on, so a
    // program full of them took a minute per second of sound (found by
    // fuzzing). A real 6502 freezes there.
    (
        "Nsf_Emu.cpp",
        "\t\t\t\tset_warning( \"Emulation error (illegal instruction)\" );\n\t\t\t\tr.pc++;\n",
        "\t\t\t\tset_warning( \"Emulation error (illegal instruction)\" );\n\t\t\t\tr.pc++;\n\t\t\t\tif ( ++halts > 64 )\n\t\t\t\t\tset_time( end );\n",
    ),
    (
        "Nsf_Emu.cpp",
        "blargg_err_t Nsf_Emu::run_clocks( blip_time_t& duration, int )\n{\n\tset_time( 0 );\n",
        "blargg_err_t Nsf_Emu::run_clocks( blip_time_t& duration, int )\n{\n\tint halts = 0;\n\tset_time( 0 );\n",
    ),
    // VGM: a loop point past the end of the file is ignored, and PCM data
    // is read only from within the file (a seek took it anywhere) (found by
    // fuzzing).
    (
        "Vgm_Emu.cpp",
        "\tif ( get_le32( h.loop_offset ) )\n",
        "\tif ( get_le32( h.loop_offset ) && get_le32( h.loop_offset ) + offsetof (header_t,loop_offset) < (unsigned long) new_size )\n",
    ),
    (
        "Vgm_Emu_Impl.cpp",
        "write_pcm( vgm_time, *pcm_pos++ );",
        "write_pcm( vgm_time, (uintptr_t) pcm_pos >= (uintptr_t) data && (uintptr_t) pcm_pos < (uintptr_t) data_end ? *pcm_pos : 0x80 );\n\t\t\t\t\tpcm_pos++;",
    ),
    // VGM: a PSG clock below 100 kHz (a real SN76489 runs at about 3.5 MHz)
    // is taken as the usual one: Blip_Buffer read past its end at 102 Hz
    // (found by fuzzing).
    (
        "Vgm_Emu.cpp",
        "\tpsg_rate &= 0x0FFFFFFF;\n",
        "\tpsg_rate &= 0x0FFFFFFF;\n\tif ( psg_rate < 100000 )\n\t\tpsg_rate = 3579545;\n",
    ),
    // VGM: a write to an FM chip the file does not enable went through when
    // its time had not moved on, to a chip never reset: the Nuked YM2612's
    // write buffer index was garbage (found by fuzzing). A disabled chip
    // takes no writes.
    (
        "Vgm_Emu_Impl.cpp",
        "\tint count = time - last_time;\n\tif ( count > 0 )\n\t{\n\t\tif ( last_time < 0 )\n\t\t\treturn false;\n",
        "\tif ( last_time < 0 )\n\t\treturn false;\n\tint count = time - last_time;\n\tif ( count > 0 )\n\t{\n",
    ),
    // A file is loaded with 16 zero bytes after it, which the emulators may
    // read but are not counted in its size: VGM's commands (and its scan
    // for FM chips) read their arguments past the end of a file cut short
    // (found by fuzzing).
    (
        "Gme_File.cpp",
        "\tRETURN_ERR( file_data.resize( in.remain() ) );\n\tRETURN_ERR( in.read( file_data.begin(), file_data.size() ) );\n\tif ( type()->track_count == 1 )\n\t{\n\t\tRETURN_ERR( tracks.resize( 2 ) );\n\t\ttracks[0] = 0, tracks[1] = file_data.size();\n\t}\n\treturn load_mem_( file_data.begin(), file_data.size() );\n",
        "\tlong size = in.remain();\n\tRETURN_ERR( file_data.resize( size + 16 ) );\n\tmemset( file_data.begin() + size, 0, 16 );\n\tRETURN_ERR( in.read( file_data.begin(), size ) );\n\tif ( type()->track_count == 1 )\n\t{\n\t\tRETURN_ERR( tracks.resize( 2 ) );\n\t\ttracks[0] = 0, tracks[1] = size;\n\t}\n\treturn load_mem_( file_data.begin(), size );\n",
    ),
    // NSF: FDS tunes (Famicom Disk System) run from RAM, from $6000 to
    // $FFFF, and may load at $6000: libgme refused them ("invalid load
    // address"). In FDS mode memory is RAM there, and the bank registers
    // ($5FF6 and $5FF7 for $6000 and $7000, then $5FF8 on) copy banks into
    // it, as the NSF format has it.
    (
        "Nsf_Emu.h",
        "\tbyte sram [0x2000];\n",
        "\tbyte sram [0x2000];\n\t// Chippy: FDS NSFs run in RAM ($6000 to $FFFF), banks copied in.\n\tbool fds_mode;\n\tint fds_initial [10];\n\tbyte fds_ram [0x8000];\n\tvoid fds_load_bank( int slot, int bank );\n",
    ),
    (
        "Nsf_Emu.cpp",
        "\tfds   = 0;\n\tmmc5  = 0;\n",
        "\tfds   = 0;\n\tmmc5  = 0;\n\tfds_mode = false;\n",
    ),
    (
        "Nsf_Emu.cpp",
        "\tif ( load_addr < rom_begin || init_addr < rom_begin )\n",
        "\tfds_mode = (header_.chip_flags & fds_flag) != 0;\n\tnes_addr_t const lowest = fds_mode ? (nes_addr_t) sram_addr : (nes_addr_t) rom_begin;\n\tif ( load_addr < lowest || init_addr < lowest )\n",
    ),
    (
        "Nsf_Emu.cpp",
        "\tpal_only = (header_.speed_flags & 3) == 1;\n",
        "\tif ( fds_mode )\n\t{\n\t\tbool switched = false;\n\t\tfor ( int i = 0; i < bank_count; i++ )\n\t\t\tif ( header_.banks [i] )\n\t\t\t\tswitched = true;\n\t\tint first = (int) (load_addr - sram_addr) / bank_size;\n\t\tfor ( int s = 0; s < 10; s++ )\n\t\t{\n\t\t\tif ( switched )\n\t\t\t\tfds_initial [s] = s < 2 ? header_.banks [6 + s] : header_.banks [s - 2];\n\t\t\telse\n\t\t\t{\n\t\t\t\tunsigned b = s - first;\n\t\t\t\tfds_initial [s] = b < (unsigned) total_banks ? (int) b : -1;\n\t\t\t}\n\t\t}\n\t}\n\n\tpal_only = (header_.speed_flags & 3) == 1;\n",
    ),
    (
        "Nsf_Emu.cpp",
        "blargg_err_t Nsf_Emu::start_track_( int track )\n{",
        "void Nsf_Emu::fds_load_bank( int slot, int bank )\n{\n\tbyte* out = slot < 2 ? sram + slot * bank_size : fds_ram + (slot - 2) * bank_size;\n\tif ( bank < 0 )\n\t{\n\t\tmemset( out, 0, bank_size );\n\t\treturn;\n\t}\n\tint32_t offset = rom.mask_addr( bank * (int32_t) bank_size );\n\tif ( offset >= rom.size() )\n\t\tset_warning( \"Invalid bank\" );\n\tmemcpy( out, rom.at_addr( offset ), bank_size );\n}\n\nblargg_err_t Nsf_Emu::start_track_( int track )\n{",
    ),
    (
        "Nsf_Emu.cpp",
        "\t\tcpu_write( bank_select_addr + i, initial_banks [i] );\n",
        "\t\tcpu_write( bank_select_addr + i, initial_banks [i] );\n\tif ( fds_mode )\n\t{\n\t\tmemset( fds_ram, 0, sizeof fds_ram );\n\t\tcpu::map_code( 0x8000, sizeof fds_ram, fds_ram );\n\t\tfor ( int s = 0; s < 10; s++ )\n\t\t\tfds_load_bank( s, fds_initial [s] );\n\t}\n",
    ),
    (
        "nes_cpu_io.h",
        "\tunsigned bank = addr - bank_select_addr;\n",
        "\tif ( fds_mode )\n\t{\n\t\tif ( addr >= 0x8000 )\n\t\t{\n\t\t\tfds_ram [addr - 0x8000] = data;\n\t\t\treturn;\n\t\t}\n\t\tunsigned slot = addr - (bank_select_addr - 2);\n\t\tif ( slot < 10 )\n\t\t{\n\t\t\tfds_load_bank( slot, data );\n\t\t\treturn;\n\t\t}\n\t}\n\n\tunsigned bank = addr - bank_select_addr;\n",
    ),
    // SPC: muting samples rather than whole voices, each voice on its own
    // (`chippy_gme_spc_mute_samples`): a table of 8 voices × 33 bytes, a
    // bit per sample number (SRCN), bit 256 for the noise. A drum part
    // plays on any voice, between the notes of others: its samples go
    // quiet wherever they play, the voice's other notes don't.
    (
        "Spc_Dsp.h",
        "\tvoid mute_voices( int mask );",
        "\tvoid mute_voices( int mask );\n\t// Chippy: mutes samples per voice (8 x 33 bytes, see Spc_Emu.cpp).\n\tvoid mute_samples( unsigned char const* table );",
    ),
    (
        "Spc_Dsp.h",
        "\t\tint mute_mask;\n",
        "\t\tint mute_mask;\n\t\tunsigned char muted_samples [8] [33];\n",
    ),
    (
        "Spc_Dsp.cpp",
        "void Spc_Dsp::mute_voices( int mask )\n{",
        "void Spc_Dsp::mute_samples( unsigned char const* table )\n{\n\tif ( table )\n\t\tmemcpy( m.muted_samples, table, sizeof m.muted_samples );\n\telse\n\t\tmemset( m.muted_samples, 0, sizeof m.muted_samples );\n}\n\nvoid Spc_Dsp::mute_voices( int mask )\n{",
    ),
    (
        "Spc_Dsp.cpp",
        "\t\t\t\t\t// Output\n\t\t\t\t\tint l = output * v->volume [0];",
        "\t\t\t\t\t// Output\n\t\t\t\t\t{\n\t\t\t\t\t\tint const which = (REG(non) & vbit) ? 256 : VREG(v_regs,srcn);\n\t\t\t\t\t\tif ( m.muted_samples [v - m.voices] [which >> 3] >> (which & 7) & 1 )\n\t\t\t\t\t\t\toutput = 0;\n\t\t\t\t\t}\n\t\t\t\t\tint l = output * v->volume [0];",
    ),
    (
        "Snes_Spc.h",
        "\tvoid mute_voices( int mask );",
        "\tvoid mute_voices( int mask );\n\tvoid mute_samples( unsigned char const* table ) { dsp.mute_samples( table ); }",
    ),
    (
        "Spc_Emu.h",
        "class Spc_Emu : public Music_Emu {\npublic:\n",
        "class Spc_Emu : public Music_Emu {\npublic:\n\tvoid chippy_mute_samples( unsigned char const* table ) { apu.mute_samples( table ); }\n",
    ),
    (
        "Spc_Emu.cpp",
        "void Spc_Emu::enable_accuracy_( bool b )",
        "extern \"C\" void chippy_gme_spc_mute_samples( Music_Emu* emu, unsigned char const* table )\n{\n\tif ( emu && emu->type() == gme_spc_type )\n\t\tstatic_cast<Spc_Emu*>( emu )->chippy_mute_samples( table );\n}\n\nvoid Spc_Emu::enable_accuracy_( bool b )",
    ),
];

/// Copies `from` to `to` (leaving out `.git`).
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_name() == ".git" {
            continue;
        }
        let dst = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), &dst).unwrap();
        }
    }
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../third_party/game-music-emu");
    if !root.join("CMakeLists.txt").exists() {
        panic!(
            "third_party/game-music-emu is missing: run `git submodule update --init --recursive`"
        );
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=hooks");
    println!("cargo:rerun-if-changed={}", root.join("gme").display());
    let src = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("gme-src");
    let _ = std::fs::remove_dir_all(&src);
    copy_tree(&root, &src);
    for (file, find, put) in PATCHES {
        let path = src.join("gme").join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            text.matches(find).count(),
            1,
            "{file}: the text to patch isn't there once: {find}"
        );
        std::fs::write(&path, text.replacen(find, put, 1)).unwrap();
    }
    // hooks/config.h switches on libgme's register-write hook points; their
    // other end, hooks.cpp, is built below and linked after libgme.
    let hooks = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("hooks");
    let dst = cmake::Config::new(&src)
        .define("GME_BUILD_SHARED", "OFF")
        .define("GME_BUILD_STATIC", "ON")
        .define("GME_BUILD_TESTING", "OFF")
        .define("GME_BUILD_EXAMPLES", "OFF")
        .define("GME_ZLIB", "OFF")
        .define("GME_ENABLE_UBSAN", "OFF")
        .define("ENABLE_UBSAN", "OFF")
        .define("BUILD_TESTING", "OFF")
        .define("CMAKE_POSITION_INDEPENDENT_CODE", "ON")
        .cxxflag("-DHAVE_CONFIG_H")
        .cxxflag(format!("-I\"{}\"", hooks.display()))
        .profile("Release")
        .build();
    for sub in ["lib", "lib64"] {
        println!("cargo:rustc-link-search=native={}", dst.join(sub).display());
    }
    println!("cargo:rustc-link-lib=static=gme");
    cc::Build::new()
        .cpp(true)
        .file(hooks.join("hooks.cpp"))
        .include(&hooks)
        .compile("chippy_gme_hooks");
    let target = std::env::var("TARGET").unwrap_or_default();
    if target.contains("apple") {
        println!("cargo:rustc-link-lib=c++");
    } else if target.contains("android") {
        println!("cargo:rustc-link-lib=c++_shared");
    } else if target.contains("windows-gnu") {
        // Linked statically by .cargo/config.toml: Windows has no
        // libstdc++ DLL.
    } else if !target.contains("msvc") {
        println!("cargo:rustc-link-lib=stdc++");
    }
}
