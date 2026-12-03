//! What a file is, judged by its extension (or, for a file without one,
//! by its first bytes: [`sniff`]).

use std::collections::HashSet;
use std::path::Path;
use std::sync::OnceLock;

/// Which decoder handles a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Codec {
    /// Game Music Emu: NSF, NSFE, SPC, VGM, GBS, HES, KSS, AY, SAP, GYM.
    Gme,
    /// Nintendo 64 USF / miniUSF (lazyusf2).
    Usf,
    /// Common formats through Symphonia: MP3, FLAC, WAV, OGG, M4A...; the
    /// ones it cannot decode (Opus, WMA, AC-3) fall through to vgmstream's
    /// FFmpeg.
    Common,
    /// Everything else vgmstream knows (hundreds of game formats).
    Vgmstream,
    /// Standard MIDI files, played through a SoundFont.
    Midi,
    /// Audio Overload SDK: PSF, PSF2, SSF, DSF, QSF, SPU.
    Ao,
    /// Commodore 64 SID tunes (libsidplayfp).
    Sid,
    /// Sega Master System / Game Gear SGC.
    Sgc,
    /// Game Boy Advance GSF (mGBA).
    Gsf,
    /// Nintendo DS 2SF (vio2sf).
    Twosf,
    /// Bandai WonderSwan WSR.
    Wsr,
    /// Tracker modules (libxmp).
    Module,
    /// Speex speech in Ogg (libspeex).
    Speex,
    /// Tab files (Guitar Pro, MusicXML), played through a SoundFont.
    Tab,
    /// CD images (BIN/CUE, CHD, GDI, CCD): their audio tracks.
    Disc,
    /// Game Boy Advance ROMs: the songs of Nintendo's m4a engine.
    GbaRom,
    /// Nintendo DS sound archives (SDAT), alone or in a DS cartridge.
    Sdat,
    /// AdLib (OPL2/OPL3) music through AdPlug.
    Adlib,
    /// S98 register logs (PC-98, PC-88...) through ymfm.
    S98,
    /// VGMs of chips GME lacks (YM2203, YM2608, YM2610, AY-3-8910),
    /// through ymfm: chosen by the file's header, never by its extension.
    YmVgm,
}

/// The most any file is read into memory whole (a DS cartridge's sound
/// archive, the biggest of what is read so, is well under it).
pub const MAX_READ: u64 = 1 << 30;

/// The biggest file a codec takes, for the codecs that read their files
/// whole into memory: none of their formats come near it, so a bigger file
/// with one of their extensions is something else that happens to share it
/// (a 40 GB genome alignment called `.bam` is not Bob's AdLib Music), and
/// reading it would only fill the memory. `None` for the codecs that read
/// as they play (common audio, vgmstream's formats, CD images).
pub fn size_limit(c: Codec) -> Option<u64> {
    match c {
        Codec::Common | Codec::Vgmstream | Codec::Disc => None,
        Codec::Sdat => Some(MAX_READ),
        _ => Some(256 << 20),
    }
}

/// Whether a file of `size` bytes with extension `ext` is too big to be
/// what the extension says (see [`size_limit`]).
pub fn too_big(ext: &str, size: u64) -> bool {
    match kind_of_ext(ext) {
        FileKind::Audio(c) => size_limit(c).is_some_and(|limit| size > limit),
        _ => false,
    }
}

/// A size for messages: "40.2 GB".
pub fn size_text(n: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} bytes")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    SevenZip,
    Tar,
    TarGz,
    /// RAR (and RSN: SNES music packed in RAR).
    Rar,
    /// A game disc's files (ISO, CSO, GCM...).
    Image,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Archive(ArchiveKind),
    Audio(Codec),
    /// A playlist (M3U, M3U8, PLS): opened as a list of the tracks it names.
    Playlist,
    Image,
    Other,
}

/// GME formats that can hold several tracks (opening the file may reveal a
/// list to descend into).
pub const GME_MULTI: &[&str] = &["nsf", "nsfe", "gbs", "hes", "kss", "ay", "sap"];
pub const GME_SINGLE: &[&str] = &["spc", "vgm", "vgz", "gym"];
pub const USF: &[&str] = &["usf", "miniusf"];
pub const COMMON: &[&str] = &[
    "mp3", "mp2", "mp1", "flac", "wav", "wave", "ogg", "oga", "m4a", "m4b", "mp4", "aac", "alac",
    "aif", "aiff", "aifc", "caf", "mka", "webm", "opus", "wma", "ac3",
    // Other names for the same containers: iPhone ringtones, Flash and
    // 3GPP audio, Ogg and WebM audio, MPEG audio.
    "m4r", "f4a", "3gp", "3g2", "ogx", "weba", "mpga",
    // Through vgmstream's FFmpeg: Monkey's Audio, WavPack, TTA, TAK,
    // Musepack, Shorten, RealAudio, Sun/NeXT audio, Wave64, DSDIFF, DTS,
    // Windows Media (ASF), Creative Voice (VOC, DOS Sound Blaster), AMR
    // (phones' voice recordings).
    "ape", "wv", "tta", "tak", "mpc", "mp+", "mpp", "shn", "ra", "rm", "au", "w64", "dff", "dts",
    "asf", "voc", "amr",
];
/// Common formats Symphonia cannot decode: straight to vgmstream's FFmpeg
/// (Symphonia's probe can take some of them for MP3). Raw AAC is left out
/// of Symphonia's probe (see `decode::sym`).
pub const FFMPEG_FIRST: &[&str] = &[
    "wma", "ac3", "ape", "wv", "tta", "tak", "mpc", "mp+", "mpp", "shn", "ra", "rm", "au", "w64",
    "dff", "dts", "asf", "voc", "amr", "aac",
];
pub const AO: &[&str] = &[
    "psf", "minipsf", "psf1", "minipsf1", "psf2", "minipsf2", "ssf", "minissf", "dsf", "minidsf",
    "qsf", "miniqsf", "spu",
];
pub const SID: &[&str] = &["sid", "psid", "rsid"];
pub const SGC: &[&str] = &["sgc"];
pub const GSF: &[&str] = &["gsf", "minigsf"];
pub const TWOSF: &[&str] = &["2sf", "mini2sf"];
pub const WSR: &[&str] = &["wsr"];
pub const GBA_ROM: &[&str] = &["gba", "agb"];
pub const SDAT: &[&str] = &["sdat", "nds"];
pub const MODULES: &[&str] = &[
    "mod", "xm", "s3m", "it", "mtm", "669", "med", "mmd0", "mmd1", "mmd2", "mmd3", "okt", "stm",
    "far", "ult", "ptm", "dbm", "amf", "mdl", "digi", "psm", "j2b", "gdm", "imf", "dsm", "stx",
    "liq", "masi", "mgt", "rtm", "emod", "fnk", "ims", "xmf", "umx", "abk", "coco",
];
/// Standard MIDI files, and the DOS and Windows formats that are MIDI in
/// other clothes ([`crate::decode::dosmidi`]): DMX MUS (Doom...), Miles
/// XMIDI, HMI's HMP and HMI, and Windows' MIDS streams.
pub const MIDI: &[&str] = &[
    "mid", "midi", "kar", "rmi", "smf", "mus", "xmi", "xmid", "hmp", "hmi", "mids",
];
/// Tab files: Guitar Pro 3 to 5 and 7 to 8, MusicXML.
pub const TAB: &[&str] = tablature::song::EXTENSIONS;
/// CD images and their sheets.
pub const DISC: &[&str] = crate::decode::disc::EXTENSIONS;
/// AdLib music, through AdPlug ([`crate::decode::adlib`]). IMF (taken by
/// tracker modules first) and MUS (DMX MUS first) come here when those
/// can't read them, as do VGMs logging only the AdLib's chips.
pub const ADLIB: &[&str] = &[
    "dro", "wlf", "adlib", "rad", "hsc", "hsp", "a2m", "a2t", "amd", "xms", "bam", "cmf", "adl",
    "d00", "dfm", "ksm", "mad", "mdy", "ims", "mdi", "sci", "laa", "mkj", "cff", "dmo", "dtm",
    "mtk", "mtr", "rac", "raw", "sat", "sa2", "xad", "bmf", "lds", "plx", "rol", "xsm", "pis",
    "msc", "rix", "mkf", "jbm", "got", "sop", "hsq", "sqx", "sdb", "agd", "ha2", "fmk", "sng",
    "wm",
];
/// Extensions AdPlug shares with another decoder, which tries first: it
/// gets them when that one can't read the file (AdLib IMS songs, S3Ms of
/// AdLib instruments).
pub const ADLIB_TOO: &[&str] = &["ims", "s3m", "imf", "mus"];
/// Register logs of Japanese computers' sound chips (PC-98, PC-88, X1,
/// MSX...).
pub const S98: &[&str] = &["s98"];
pub const SPEEX: &[&str] = &["spx"];
pub const IMAGES: &[&str] = &["jpg", "jpeg", "png", "gif", "bmp", "webp"];
/// Playlists ([`crate::playlist_file`]).
pub const PLAYLISTS: &[&str] = &["m3u", "m3u8", "pls", "xspf", "wpl"];

/// Extensions vgmstream accepts that are better shown as something else, or
/// are too generic to call music.
const VGMSTREAM_SKIP: &[&str] = &[
    "txt", "zip", "7z", "rar", "rsn", "jpg", "png", "nfo", "m3u", "pdf", "exe", "dll",
];

fn vgmstream_exts() -> &'static HashSet<String> {
    static EXTS: OnceLock<HashSet<String>> = OnceLock::new();
    EXTS.get_or_init(|| {
        crate::decode::vgm::extensions()
            .into_iter()
            .filter(|e| !VGMSTREAM_SKIP.contains(&e.as_str()))
            .collect()
    })
}

/// The lowercase extension of a file name ("" when none). `.tar.gz` gives
/// "tar.gz".
pub fn extension(name: &str) -> String {
    let lower = name.to_lowercase();
    if lower.ends_with(".tar.gz") {
        return "tar.gz".into();
    }
    match lower.rfind('.') {
        Some(i) if i > 0 && i + 1 < lower.len() => lower[i + 1..].to_string(),
        _ => String::new(),
    }
}

pub fn kind_of(name: &str) -> FileKind {
    kind_of_ext(&extension(name))
}

/// What a file with this (lowercase) extension is.
pub fn kind_of_ext(e: &str) -> FileKind {
    match e {
        "zip" => return FileKind::Archive(ArchiveKind::Zip),
        "7z" => return FileKind::Archive(ArchiveKind::SevenZip),
        "tar" => return FileKind::Archive(ArchiveKind::Tar),
        "tgz" | "tar.gz" => return FileKind::Archive(ArchiveKind::TarGz),
        "rar" | "rsn" => return FileKind::Archive(ArchiveKind::Rar),
        _ if PLAYLISTS.contains(&e) => return FileKind::Playlist,
        _ if crate::image::FOLDER_IMAGES.contains(&e) => {
            return FileKind::Archive(ArchiveKind::Image)
        }
        _ => {}
    }
    if GME_MULTI.contains(&e) || GME_SINGLE.contains(&e) {
        return FileKind::Audio(Codec::Gme);
    }
    if USF.contains(&e) {
        return FileKind::Audio(Codec::Usf);
    }
    if COMMON.contains(&e) {
        return FileKind::Audio(Codec::Common);
    }
    if AO.contains(&e) {
        return FileKind::Audio(Codec::Ao);
    }
    if SID.contains(&e) {
        return FileKind::Audio(Codec::Sid);
    }
    if SGC.contains(&e) {
        return FileKind::Audio(Codec::Sgc);
    }
    if GSF.contains(&e) {
        return FileKind::Audio(Codec::Gsf);
    }
    if TWOSF.contains(&e) {
        return FileKind::Audio(Codec::Twosf);
    }
    if WSR.contains(&e) {
        return FileKind::Audio(Codec::Wsr);
    }
    if GBA_ROM.contains(&e) {
        return FileKind::Audio(Codec::GbaRom);
    }
    if SDAT.contains(&e) {
        return FileKind::Audio(Codec::Sdat);
    }
    if MODULES.contains(&e) {
        return FileKind::Audio(Codec::Module);
    }
    if MIDI.contains(&e) {
        return FileKind::Audio(Codec::Midi);
    }
    if TAB.contains(&e) {
        return FileKind::Audio(Codec::Tab);
    }
    if ADLIB.contains(&e) {
        return FileKind::Audio(Codec::Adlib);
    }
    if S98.contains(&e) {
        return FileKind::Audio(Codec::S98);
    }
    if SPEEX.contains(&e) {
        return FileKind::Audio(Codec::Speex);
    }
    if DISC.contains(&e) {
        return FileKind::Audio(Codec::Disc);
    }
    if IMAGES.contains(&e) {
        return FileKind::Image;
    }
    if !e.is_empty() && vgmstream_exts().contains(e) {
        return FileKind::Audio(Codec::Vgmstream);
    }
    FileKind::Other
}

pub fn kind_of_path(p: &Path) -> FileKind {
    p.file_name()
        .map(|n| kind_of(&n.to_string_lossy()))
        .unwrap_or(FileKind::Other)
}

/// Whether a file plays through the SoundFont (MIDI files and tab files).
pub fn plays_through_soundfont(name: &str) -> bool {
    kind_plays_through_soundfont(kind_of(name))
}

/// [`plays_through_soundfont`] for a file of this kind.
pub fn kind_plays_through_soundfont(kind: FileKind) -> bool {
    matches!(
        kind,
        FileKind::Audio(Codec::Midi) | FileKind::Audio(Codec::Tab)
    )
}

/// Whether opening this file might show a list of tracks rather than play.
pub fn may_hold_tracks(name: &str) -> bool {
    may_hold_tracks_ext(&extension(name))
}

/// [`may_hold_tracks`] for a file with this (lowercase) extension.
pub fn may_hold_tracks_ext(ext: &str) -> bool {
    match kind_of_ext(ext) {
        FileKind::Audio(Codec::Gme) => GME_MULTI.contains(&ext),
        // XMIDI files can hold several songs.
        FileKind::Audio(Codec::Midi) => matches!(ext, "xmi" | "xmid"),
        FileKind::Audio(
            Codec::Vgmstream
            | Codec::Sid
            | Codec::Sgc
            | Codec::Wsr
            | Codec::Disc
            | Codec::GbaRom
            | Codec::Sdat
            | Codec::Adlib,
        ) => true,
        _ => false,
    }
}

/// Whether a file with this (lowercase) extension is a CD image or a game
/// ROM (CHD, CUE, GDI, CCD, GBA and DS ROMs, DS sound archives): files that
/// can be huge, hold any number of tracks (none, even), and are costly to
/// look inside.
pub fn is_game_image_ext(ext: &str) -> bool {
    matches!(
        kind_of_ext(ext),
        FileKind::Audio(Codec::Disc | Codec::GbaRom | Codec::Sdat)
    )
}

/// How many of a file's first bytes [`sniff`] looks at.
pub const SNIFF_LEN: usize = 8192;

/// The extension a file without one would have, judged by its first bytes
/// (up to [`SNIFF_LEN`] of them): music files saved without their extension
/// are listed and played as what they are. Only formats with a clear
/// signature are recognised.
pub fn sniff(d: &[u8]) -> Option<&'static str> {
    let at = |off: usize, magic: &[u8]| d.get(off..off + magic.len()) == Some(magic);
    let ext = if at(0, b"fLaC") {
        "flac"
    } else if at(0, b"RIFF") && at(8, b"WAVE") {
        "wav"
    } else if at(0, b"RIFF") && at(8, b"RMID") {
        "rmi"
    } else if at(0, b"OggS") {
        if d.windows(8).take(128).any(|w| w == b"OpusHead") {
            "opus"
        } else {
            "ogg"
        }
    } else if at(0, b"FORM") && (at(8, b"AIFF") || at(8, b"AIFC")) {
        "aiff"
    } else if at(4, b"ftyp") {
        "m4a"
    } else if at(0, b"caff") {
        "caf"
    } else if at(0, &[0x1a, 0x45, 0xdf, 0xa3]) {
        "mka"
    } else if at(0, b"#!AMR") {
        "amr"
    } else if at(0, b"MAC ") {
        "ape"
    } else if at(0, b"wvpk") {
        "wv"
    } else if at(0, b"TTA1") {
        "tta"
    } else if at(0, b"tBaK") {
        "tak"
    } else if at(0, b"MPCK") || at(0, b"MP+") {
        "mpc"
    } else if at(0, b"ajkg") {
        "shn"
    } else if at(0, b".snd") {
        "au"
    } else if at(0, b"FRM8") {
        "dff"
    } else if at(0, b"Creative Voice File\x1a") {
        "voc"
    } else if at(0, &[0x30, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11]) {
        "wma"
    } else if at(0, b"NESM\x1a") {
        "nsf"
    } else if at(0, b"NSFE") {
        "nsfe"
    } else if at(0, b"SNES-SPC700 Sound File Data") {
        "spc"
    } else if at(0, b"Vgm ") {
        "vgm"
    } else if at(0, b"GBS\x01") {
        "gbs"
    } else if at(0, b"HESM") {
        "hes"
    } else if at(0, b"KSCC") || at(0, b"KSSX") {
        "kss"
    } else if at(0, b"ZXAYEMUL") {
        "ay"
    } else if at(0, b"SAP\r\n") {
        "sap"
    } else if at(0, b"GYMX") {
        "gym"
    } else if at(0, b"PSF") {
        match d.get(3)? {
            0x01 => "psf",
            0x02 => "psf2",
            0x11 => "ssf",
            0x12 => "dsf",
            0x21 => "usf",
            0x22 => "gsf",
            0x24 => "2sf",
            0x41 => "qsf",
            _ => return None,
        }
    } else if at(0, b"PSID") || at(0, b"RSID") {
        "sid"
    } else if at(0, b"SGC\x1a") {
        "sgc"
    } else if at(0, b"MThd") {
        "mid"
    } else if at(0, b"MUS\x1a") {
        "mus"
    } else if at(0, b"Extended Module: ") {
        "xm"
    } else if at(0x2c, b"SCRM") {
        "s3m"
    } else if at(0, b"IMPM") {
        "it"
    } else if at(1080, b"M.K.") || at(1080, b"M!K!") || at(1080, b"FLT4") {
        "mod"
    } else if at(0, b"DBRAWOPL") {
        "dro"
    } else if at(0, b"S98") && matches!(d.get(3), Some(b'1'..=b'3')) {
        "s98"
    } else if at(0, b"ID3") || is_mpeg_audio(d) {
        "mp3"
    } else {
        return None;
    };
    Some(ext)
}

/// Whether the bytes start with two MPEG audio frames in a row (an MP3
/// without tags).
fn is_mpeg_audio(d: &[u8]) -> bool {
    let frame_len = |h: &[u8]| -> Option<usize> {
        if h.len() < 4 || h[0] != 0xff || h[1] & 0xe0 != 0xe0 {
            return None;
        }
        let version = (h[1] >> 3) & 3; // 0: 2.5, 2: 2, 3: 1
        let layer = (h[1] >> 1) & 3; // 1: III, 2: II, 3: I
        let bitrate = (h[2] >> 4) as usize;
        let rate = ((h[2] >> 2) & 3) as usize;
        if version == 1 || layer == 0 || bitrate == 0 || bitrate == 15 || rate == 3 {
            return None;
        }
        let padding = ((h[2] >> 1) & 1) as usize;
        const V1: [[u32; 15]; 3] = [
            [
                0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448,
            ],
            [
                0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
            ],
            [
                0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
            ],
        ];
        const V2: [[u32; 15]; 2] = [
            [
                0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256,
            ],
            [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
        ];
        let rates = match version {
            3 => [44100, 48000, 32000],
            2 => [22050, 24000, 16000],
            _ => [11025, 12000, 8000],
        };
        let sr = rates[rate] as usize;
        let kbps = if version == 3 {
            V1[(3 - layer) as usize][bitrate]
        } else {
            V2[if layer == 3 { 0 } else { 1 }][bitrate]
        } as usize;
        Some(match layer {
            3 => (12 * kbps * 1000 / sr + padding) * 4,
            1 if version != 3 => 72 * kbps * 1000 / sr + padding,
            _ => 144 * kbps * 1000 / sr + padding,
        })
    };
    let Some(n) = frame_len(d) else { return false };
    n >= 4 && d.get(n..).and_then(frame_len).is_some()
}

/// Splits a file name into the part shown bright and the extension shown
/// dim: "Song.flac" -> ("Song", ".flac"). Names without an extension, and
/// names starting with a dot, have no dim part.
pub fn split_name(name: &str) -> (&str, &str) {
    let lower = name.to_lowercase();
    let cut = if lower.ends_with(".tar.gz") {
        Some(name.len() - 7)
    } else {
        name.rfind('.').filter(|&i| i > 0 && i + 1 < name.len())
    };
    match cut {
        Some(i) => (&name[..i], &name[i..]),
        None => (name, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn too_big_for_its_format() {
        // A 40 GB genome alignment is no AdLib tune; a 40 GB WAV is a WAV.
        assert!(too_big("bam", 40 << 30));
        assert!(!too_big("bam", 4096));
        assert!(!too_big("wav", 40 << 30));
        assert!(!too_big("txt", 40 << 30));
        assert!(too_big("nds", 2 << 30));
        assert!(!too_big("nds", 512 << 20));
        assert_eq!(size_text(40 << 30), "40.0 GB");
        assert_eq!(size_text(512), "512 bytes");
    }

    #[test]
    fn kinds() {
        assert_eq!(kind_of("a.NSFE"), FileKind::Audio(Codec::Gme));
        assert_eq!(kind_of("a.miniusf"), FileKind::Audio(Codec::Usf));
        assert_eq!(kind_of("a.flac"), FileKind::Audio(Codec::Common));
        assert_eq!(kind_of("a.opus"), FileKind::Audio(Codec::Common));
        assert_eq!(kind_of("x.tar.gz"), FileKind::Archive(ArchiveKind::TarGz));
        assert_eq!(kind_of("cover.JPG"), FileKind::Image);
        assert_eq!(kind_of("game.iso"), FileKind::Archive(ArchiveKind::Image));
        assert_eq!(kind_of("game.cso"), FileKind::Archive(ArchiveKind::Image));
        assert_eq!(kind_of("song.adx"), FileKind::Audio(Codec::Vgmstream));
        assert_eq!(kind_of("riff.gp5"), FileKind::Audio(Codec::Tab));
        assert_eq!(kind_of("riff.GP"), FileKind::Audio(Codec::Tab));
        assert_eq!(kind_of("score.mxl"), FileKind::Audio(Codec::Tab));
        assert_eq!(kind_of("Game.CUE"), FileKind::Audio(Codec::Disc));
        assert_eq!(kind_of("game.chd"), FileKind::Audio(Codec::Disc));
        assert!(may_hold_tracks("disc.gdi") && may_hold_tracks("disc.ccd"));
        assert!(is_game_image_ext("chd") && is_game_image_ext("cue") && is_game_image_ext("nds"));
        assert!(!is_game_image_ext("nsf") && !is_game_image_ext("flac"));
        assert!(plays_through_soundfont("a.mid") && plays_through_soundfont("a.gp4"));
        assert!(!plays_through_soundfont("a.nsf"));
        assert_eq!(kind_of("Mix.M3U8"), FileKind::Playlist);
        assert_eq!(kind_of("talk.spx"), FileKind::Audio(Codec::Speex));
        assert_eq!(kind_of("radio.pls"), FileKind::Playlist);
        assert_eq!(kind_of("Mix.xspf"), FileKind::Playlist);
        assert_eq!(kind_of("Mix.WPL"), FileKind::Playlist);
        assert_eq!(kind_of("readme.txt"), FileKind::Other);
        assert_eq!(kind_of("noext"), FileKind::Other);
    }

    #[test]
    fn sniffing() {
        assert_eq!(sniff(b"fLaC\0\0\0\x22"), Some("flac"));
        assert_eq!(sniff(b"MAC \x96\x0f"), Some("ape"));
        assert_eq!(sniff(b"#!AMR\n<"), Some("amr"));
        assert_eq!(sniff(b"#!AMR-WB\n"), Some("amr"));
        assert_eq!(sniff(b"NESM\x1a\x01"), Some("nsf"));
        assert_eq!(sniff(b"PSF\x22rest"), Some("gsf"));
        assert_eq!(sniff(b"S981\0\0\0\0"), Some("s98"));
        // Two MPEG-1 layer III frames, 128 kbit/s at 44.1 kHz (417 bytes).
        let mut mp3 = vec![0u8; 900];
        mp3[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        mp3[417..421].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        assert_eq!(sniff(&mp3), Some("mp3"));
        // A lone frame header is not enough.
        mp3[417] = 0;
        assert_eq!(sniff(&mp3), None);
        assert_eq!(sniff(b"plain text, not music"), None);
    }

    #[test]
    fn split() {
        assert_eq!(split_name("Song.flac"), ("Song", ".flac"));
        assert_eq!(split_name("a.b.c"), ("a.b", ".c"));
        assert_eq!(split_name(".hidden"), (".hidden", ""));
        assert_eq!(split_name("pack.tar.gz"), ("pack", ".tar.gz"));
        assert_eq!(split_name("plain"), ("plain", ""));
    }
}
