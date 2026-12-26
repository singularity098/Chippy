//! Plays Nintendo DS sequences (SSEQ) the way the DS's sound library
//! does: up to 16 tracks of a byte code much like MIDI's, run 192 times a
//! second, playing notes on the DS's 16 sound channels (samples on all of
//! them, square waves on 8-13 and noise on 14-15) with envelopes,
//! portamento, modulation and pitch bends.
//!
//! A port to Rust of Naram Qashat's SSEQ Player (CyberBotX, BSD licence),
//! itself adapted from fincs' FeOS Sound System; samples are mixed with
//! linear interpolation.

use anyhow::Result;
use std::sync::Arc;

use super::DecodeOptions;

const ARM7_CLOCK: f64 = 33_513_982.0;
/// How long between the sound library's updates, in seconds.
const TICK_SECONDS: f64 = 64.0 * 2728.0 / ARM7_CLOCK;
const AMPL_K: i32 = 723;
const AMPL_MIN: i32 = -AMPL_K;
const AMPL_THRESHOLD: i32 = AMPL_MIN * 128;
const MAX_TRACKS: usize = 32;
const STACK: usize = 3;

/// A sample, decoded to 16-bit: `loop_start` then `length` samples, the
/// latter looping when `looped`.
#[derive(Debug, Clone)]
pub struct Swav {
    pub data: Vec<i16>,
    pub looped: bool,
    /// The DS timer value that plays it at its own pitch.
    pub timer: u16,
    pub loop_start: usize,
    pub length: usize,
}

/// One instrument (or one key's, or one key range's).
#[derive(Debug, Clone, Copy)]
pub struct Inst {
    pub low: u8,
    pub high: u8,
    /// 1: a sample, 2: a square wave (`swav` is its duty), 3: noise.
    pub record: u16,
    pub swav: u16,
    pub swar: u16,
    /// The key the sample plays at its own pitch.
    pub note: u8,
    pub attack: u8,
    pub decay: u8,
    pub sustain: u8,
    pub release: u8,
    pub pan: u8,
}

#[derive(Debug, Clone)]
pub struct InstEntry {
    pub record: u8,
    pub insts: Vec<Inst>,
}

/// An instrument bank, with the sample archives it plays.
#[derive(Debug, Clone, Default)]
pub struct Bank {
    pub entries: Vec<InstEntry>,
    pub wave_arcs: [Arc<Vec<Option<Arc<Swav>>>>; 4],
}

/// A sequence and what it plays.
#[derive(Debug, Clone)]
pub struct Song {
    pub data: Arc<Vec<u8>>,
    pub bank: Arc<Bank>,
    pub volume: u8,
    /// The channels it may use.
    pub channels: u16,
}

// --------------------------------------------------------------- tables

fn cnv_attack(a: u8) -> u8 {
    const LUT: [u8; 19] = [
        0x00, 0x01, 0x05, 0x0E, 0x1A, 0x26, 0x33, 0x3F, 0x49, 0x54, 0x5C, 0x64, 0x6D, 0x74, 0x7B,
        0x7F, 0x84, 0x89, 0x8F,
    ];
    let a = if a & 0x80 != 0 { 0 } else { a };
    if a >= 0x6D {
        LUT[(0x7F - a) as usize]
    } else {
        0xFF - a
    }
}

fn cnv_fall(f: u8) -> u16 {
    let f = if f & 0x80 != 0 { 0 } else { f };
    match f {
        0x7F => 0xFFFF,
        0x7E => 0x3C00,
        f if f < 0x32 => ((f as u16) << 1) + 1,
        f => (0x1E00 / (0x7E - f as u32)) as u16,
    }
}

/// A volume (0-127) in centibels, -723..0.
fn cnv_sust(s: u8) -> i16 {
    const LUT: [i16; 128] = [
        -32768, -722, -721, -651, -601, -562, -530, -503, -480, -460, -442, -425, -410, -396, -383,
        -371, -360, -349, -339, -330, -321, -313, -305, -297, -289, -282, -276, -269, -263, -257,
        -251, -245, -239, -234, -229, -224, -219, -214, -210, -205, -201, -196, -192, -188, -184,
        -180, -176, -173, -169, -165, -162, -158, -155, -152, -149, -145, -142, -139, -136, -133,
        -130, -127, -125, -122, -119, -116, -114, -111, -109, -106, -103, -101, -99, -96, -94, -91,
        -89, -87, -85, -82, -80, -78, -76, -74, -72, -70, -68, -66, -64, -62, -60, -58, -56, -54,
        -52, -50, -49, -47, -45, -43, -42, -40, -38, -36, -35, -33, -31, -30, -28, -27, -25, -23,
        -22, -20, -19, -17, -16, -14, -13, -11, -10, -8, -7, -6, -4, -3, -1, 0,
    ];
    LUT[if s & 0x80 != 0 { 0x7F } else { s as usize }]
}

/// The sequence's volume (0-127) in centibels.
fn cnv_scale(s: u8) -> i16 {
    const LUT: [i16; 128] = [
        -32768, -421, -361, -325, -300, -281, -265, -252, -240, -230, -221, -212, -205, -198, -192,
        -186, -180, -175, -170, -165, -161, -156, -152, -148, -145, -141, -138, -134, -131, -128,
        -125, -122, -120, -117, -114, -112, -110, -107, -105, -103, -100, -98, -96, -94, -92, -90,
        -88, -86, -85, -83, -81, -79, -78, -76, -74, -73, -71, -70, -68, -67, -65, -64, -62, -61,
        -60, -58, -57, -56, -54, -53, -52, -51, -49, -48, -47, -46, -45, -43, -42, -41, -40, -39,
        -38, -37, -36, -35, -34, -33, -32, -31, -30, -29, -28, -27, -26, -25, -24, -23, -23, -22,
        -21, -20, -19, -18, -17, -17, -16, -15, -14, -13, -12, -12, -11, -10, -9, -9, -8, -7, -6,
        -6, -5, -4, -3, -3, -2, -1, -1, 0,
    ];
    LUT[if s & 0x80 != 0 { 0x7F } else { s as usize }]
}

fn cnv_sine(arg: i32) -> i32 {
    const LUT: [i32; 33] = [
        0, 6, 12, 19, 25, 31, 37, 43, 49, 54, 60, 65, 71, 76, 81, 85, 90, 94, 98, 102, 106, 109,
        112, 115, 117, 120, 122, 123, 125, 126, 126, 127, 127,
    ];
    let n = LUT.len() as i32;
    if arg < n {
        LUT[arg as usize]
    } else if arg < 2 * n {
        LUT[(2 * n - arg) as usize]
    } else if arg < 3 * n {
        -LUT[(arg - 2 * n) as usize]
    } else {
        -LUT[(4 * n - arg).clamp(0, n - 1) as usize]
    }
}

/// The fraction above 1 (in 1/65536) of each 768th of an octave (64 to
/// a semitone): the sound library's table.
const PITCH: [u16; 768] = [
    0x0000, 0x003B, 0x0076, 0x00B2, 0x00ED, 0x0128, 0x0164, 0x019F, 0x01DB, 0x0217, 0x0252, 0x028E,
    0x02CA, 0x0305, 0x0341, 0x037D, 0x03B9, 0x03F5, 0x0431, 0x046E, 0x04AA, 0x04E6, 0x0522, 0x055F,
    0x059B, 0x05D8, 0x0614, 0x0651, 0x068D, 0x06CA, 0x0707, 0x0743, 0x0780, 0x07BD, 0x07FA, 0x0837,
    0x0874, 0x08B1, 0x08EF, 0x092C, 0x0969, 0x09A7, 0x09E4, 0x0A21, 0x0A5F, 0x0A9C, 0x0ADA, 0x0B18,
    0x0B56, 0x0B93, 0x0BD1, 0x0C0F, 0x0C4D, 0x0C8B, 0x0CC9, 0x0D07, 0x0D45, 0x0D84, 0x0DC2, 0x0E00,
    0x0E3F, 0x0E7D, 0x0EBC, 0x0EFA, 0x0F39, 0x0F78, 0x0FB6, 0x0FF5, 0x1034, 0x1073, 0x10B2, 0x10F1,
    0x1130, 0x116F, 0x11AE, 0x11EE, 0x122D, 0x126C, 0x12AC, 0x12EB, 0x132B, 0x136B, 0x13AA, 0x13EA,
    0x142A, 0x146A, 0x14A9, 0x14E9, 0x1529, 0x1569, 0x15AA, 0x15EA, 0x162A, 0x166A, 0x16AB, 0x16EB,
    0x172C, 0x176C, 0x17AD, 0x17ED, 0x182E, 0x186F, 0x18B0, 0x18F0, 0x1931, 0x1972, 0x19B3, 0x19F5,
    0x1A36, 0x1A77, 0x1AB8, 0x1AFA, 0x1B3B, 0x1B7D, 0x1BBE, 0x1C00, 0x1C41, 0x1C83, 0x1CC5, 0x1D07,
    0x1D48, 0x1D8A, 0x1DCC, 0x1E0E, 0x1E51, 0x1E93, 0x1ED5, 0x1F17, 0x1F5A, 0x1F9C, 0x1FDF, 0x2021,
    0x2064, 0x20A6, 0x20E9, 0x212C, 0x216F, 0x21B2, 0x21F5, 0x2238, 0x227B, 0x22BE, 0x2301, 0x2344,
    0x2388, 0x23CB, 0x240E, 0x2452, 0x2496, 0x24D9, 0x251D, 0x2561, 0x25A4, 0x25E8, 0x262C, 0x2670,
    0x26B4, 0x26F8, 0x273D, 0x2781, 0x27C5, 0x280A, 0x284E, 0x2892, 0x28D7, 0x291C, 0x2960, 0x29A5,
    0x29EA, 0x2A2F, 0x2A74, 0x2AB9, 0x2AFE, 0x2B43, 0x2B88, 0x2BCD, 0x2C13, 0x2C58, 0x2C9D, 0x2CE3,
    0x2D28, 0x2D6E, 0x2DB4, 0x2DF9, 0x2E3F, 0x2E85, 0x2ECB, 0x2F11, 0x2F57, 0x2F9D, 0x2FE3, 0x302A,
    0x3070, 0x30B6, 0x30FD, 0x3143, 0x318A, 0x31D0, 0x3217, 0x325E, 0x32A5, 0x32EC, 0x3332, 0x3379,
    0x33C1, 0x3408, 0x344F, 0x3496, 0x34DD, 0x3525, 0x356C, 0x35B4, 0x35FB, 0x3643, 0x368B, 0x36D3,
    0x371A, 0x3762, 0x37AA, 0x37F2, 0x383A, 0x3883, 0x38CB, 0x3913, 0x395C, 0x39A4, 0x39ED, 0x3A35,
    0x3A7E, 0x3AC6, 0x3B0F, 0x3B58, 0x3BA1, 0x3BEA, 0x3C33, 0x3C7C, 0x3CC5, 0x3D0E, 0x3D58, 0x3DA1,
    0x3DEA, 0x3E34, 0x3E7D, 0x3EC7, 0x3F11, 0x3F5A, 0x3FA4, 0x3FEE, 0x4038, 0x4082, 0x40CC, 0x4116,
    0x4161, 0x41AB, 0x41F5, 0x4240, 0x428A, 0x42D5, 0x431F, 0x436A, 0x43B5, 0x4400, 0x444B, 0x4495,
    0x44E1, 0x452C, 0x4577, 0x45C2, 0x460D, 0x4659, 0x46A4, 0x46F0, 0x473B, 0x4787, 0x47D3, 0x481E,
    0x486A, 0x48B6, 0x4902, 0x494E, 0x499A, 0x49E6, 0x4A33, 0x4A7F, 0x4ACB, 0x4B18, 0x4B64, 0x4BB1,
    0x4BFE, 0x4C4A, 0x4C97, 0x4CE4, 0x4D31, 0x4D7E, 0x4DCB, 0x4E18, 0x4E66, 0x4EB3, 0x4F00, 0x4F4E,
    0x4F9B, 0x4FE9, 0x5036, 0x5084, 0x50D2, 0x5120, 0x516E, 0x51BC, 0x520A, 0x5258, 0x52A6, 0x52F4,
    0x5343, 0x5391, 0x53E0, 0x542E, 0x547D, 0x54CC, 0x551A, 0x5569, 0x55B8, 0x5607, 0x5656, 0x56A5,
    0x56F4, 0x5744, 0x5793, 0x57E2, 0x5832, 0x5882, 0x58D1, 0x5921, 0x5971, 0x59C1, 0x5A10, 0x5A60,
    0x5AB0, 0x5B01, 0x5B51, 0x5BA1, 0x5BF1, 0x5C42, 0x5C92, 0x5CE3, 0x5D34, 0x5D84, 0x5DD5, 0x5E26,
    0x5E77, 0x5EC8, 0x5F19, 0x5F6A, 0x5FBB, 0x600D, 0x605E, 0x60B0, 0x6101, 0x6153, 0x61A4, 0x61F6,
    0x6248, 0x629A, 0x62EC, 0x633E, 0x6390, 0x63E2, 0x6434, 0x6487, 0x64D9, 0x652C, 0x657E, 0x65D1,
    0x6624, 0x6676, 0x66C9, 0x671C, 0x676F, 0x67C2, 0x6815, 0x6869, 0x68BC, 0x690F, 0x6963, 0x69B6,
    0x6A0A, 0x6A5E, 0x6AB1, 0x6B05, 0x6B59, 0x6BAD, 0x6C01, 0x6C55, 0x6CAA, 0x6CFE, 0x6D52, 0x6DA7,
    0x6DFB, 0x6E50, 0x6EA4, 0x6EF9, 0x6F4E, 0x6FA3, 0x6FF8, 0x704D, 0x70A2, 0x70F7, 0x714D, 0x71A2,
    0x71F7, 0x724D, 0x72A2, 0x72F8, 0x734E, 0x73A4, 0x73FA, 0x7450, 0x74A6, 0x74FC, 0x7552, 0x75A8,
    0x75FF, 0x7655, 0x76AC, 0x7702, 0x7759, 0x77B0, 0x7807, 0x785E, 0x78B4, 0x790C, 0x7963, 0x79BA,
    0x7A11, 0x7A69, 0x7AC0, 0x7B18, 0x7B6F, 0x7BC7, 0x7C1F, 0x7C77, 0x7CCF, 0x7D27, 0x7D7F, 0x7DD7,
    0x7E2F, 0x7E88, 0x7EE0, 0x7F38, 0x7F91, 0x7FEA, 0x8042, 0x809B, 0x80F4, 0x814D, 0x81A6, 0x81FF,
    0x8259, 0x82B2, 0x830B, 0x8365, 0x83BE, 0x8418, 0x8472, 0x84CB, 0x8525, 0x857F, 0x85D9, 0x8633,
    0x868E, 0x86E8, 0x8742, 0x879D, 0x87F7, 0x8852, 0x88AC, 0x8907, 0x8962, 0x89BD, 0x8A18, 0x8A73,
    0x8ACE, 0x8B2A, 0x8B85, 0x8BE0, 0x8C3C, 0x8C97, 0x8CF3, 0x8D4F, 0x8DAB, 0x8E07, 0x8E63, 0x8EBF,
    0x8F1B, 0x8F77, 0x8FD4, 0x9030, 0x908C, 0x90E9, 0x9146, 0x91A2, 0x91FF, 0x925C, 0x92B9, 0x9316,
    0x9373, 0x93D1, 0x942E, 0x948C, 0x94E9, 0x9547, 0x95A4, 0x9602, 0x9660, 0x96BE, 0x971C, 0x977A,
    0x97D8, 0x9836, 0x9895, 0x98F3, 0x9952, 0x99B0, 0x9A0F, 0x9A6E, 0x9ACD, 0x9B2C, 0x9B8B, 0x9BEA,
    0x9C49, 0x9CA8, 0x9D08, 0x9D67, 0x9DC7, 0x9E26, 0x9E86, 0x9EE6, 0x9F46, 0x9FA6, 0xA006, 0xA066,
    0xA0C6, 0xA127, 0xA187, 0xA1E8, 0xA248, 0xA2A9, 0xA30A, 0xA36B, 0xA3CC, 0xA42D, 0xA48E, 0xA4EF,
    0xA550, 0xA5B2, 0xA613, 0xA675, 0xA6D6, 0xA738, 0xA79A, 0xA7FC, 0xA85E, 0xA8C0, 0xA922, 0xA984,
    0xA9E7, 0xAA49, 0xAAAC, 0xAB0E, 0xAB71, 0xABD4, 0xAC37, 0xAC9A, 0xACFD, 0xAD60, 0xADC3, 0xAE27,
    0xAE8A, 0xAEED, 0xAF51, 0xAFB5, 0xB019, 0xB07C, 0xB0E0, 0xB145, 0xB1A9, 0xB20D, 0xB271, 0xB2D6,
    0xB33A, 0xB39F, 0xB403, 0xB468, 0xB4CD, 0xB532, 0xB597, 0xB5FC, 0xB662, 0xB6C7, 0xB72C, 0xB792,
    0xB7F7, 0xB85D, 0xB8C3, 0xB929, 0xB98F, 0xB9F5, 0xBA5B, 0xBAC1, 0xBB28, 0xBB8E, 0xBBF5, 0xBC5B,
    0xBCC2, 0xBD29, 0xBD90, 0xBDF7, 0xBE5E, 0xBEC5, 0xBF2C, 0xBF94, 0xBFFB, 0xC063, 0xC0CA, 0xC132,
    0xC19A, 0xC202, 0xC26A, 0xC2D2, 0xC33A, 0xC3A2, 0xC40B, 0xC473, 0xC4DC, 0xC544, 0xC5AD, 0xC616,
    0xC67F, 0xC6E8, 0xC751, 0xC7BB, 0xC824, 0xC88D, 0xC8F7, 0xC960, 0xC9CA, 0xCA34, 0xCA9E, 0xCB08,
    0xCB72, 0xCBDC, 0xCC47, 0xCCB1, 0xCD1B, 0xCD86, 0xCDF1, 0xCE5B, 0xCEC6, 0xCF31, 0xCF9C, 0xD008,
    0xD073, 0xD0DE, 0xD14A, 0xD1B5, 0xD221, 0xD28D, 0xD2F8, 0xD364, 0xD3D0, 0xD43D, 0xD4A9, 0xD515,
    0xD582, 0xD5EE, 0xD65B, 0xD6C7, 0xD734, 0xD7A1, 0xD80E, 0xD87B, 0xD8E9, 0xD956, 0xD9C3, 0xDA31,
    0xDA9E, 0xDB0C, 0xDB7A, 0xDBE8, 0xDC56, 0xDCC4, 0xDD32, 0xDDA0, 0xDE0F, 0xDE7D, 0xDEEC, 0xDF5B,
    0xDFC9, 0xE038, 0xE0A7, 0xE116, 0xE186, 0xE1F5, 0xE264, 0xE2D4, 0xE343, 0xE3B3, 0xE423, 0xE493,
    0xE503, 0xE573, 0xE5E3, 0xE654, 0xE6C4, 0xE735, 0xE7A5, 0xE816, 0xE887, 0xE8F8, 0xE969, 0xE9DA,
    0xEA4B, 0xEABC, 0xEB2E, 0xEB9F, 0xEC11, 0xEC83, 0xECF5, 0xED66, 0xEDD9, 0xEE4B, 0xEEBD, 0xEF2F,
    0xEFA2, 0xF014, 0xF087, 0xF0FA, 0xF16D, 0xF1E0, 0xF253, 0xF2C6, 0xF339, 0xF3AD, 0xF420, 0xF494,
    0xF507, 0xF57B, 0xF5EF, 0xF663, 0xF6D7, 0xF74C, 0xF7C0, 0xF834, 0xF8A9, 0xF91E, 0xF992, 0xFA07,
    0xFA7C, 0xFAF1, 0xFB66, 0xFBDC, 0xFC51, 0xFCC7, 0xFD3C, 0xFDB2, 0xFE28, 0xFE9E, 0xFF14, 0xFF8A,
];

/// The volume register value for each amplitude, in centibels above -723
/// (the divider takes it lower): the sound library's table.
const VOLUME: [u8; 724] = [
    0x00, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
    0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
    0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
    0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
    0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
    0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
    0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02,
    0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02,
    0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x03, 0x03, 0x03,
    0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03,
    0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04,
    0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04,
    0x05, 0x05, 0x05, 0x05, 0x05, 0x05, 0x05, 0x05, 0x05, 0x05, 0x05, 0x05, 0x05, 0x05, 0x05, 0x05,
    0x05, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06,
    0x07, 0x07, 0x07, 0x07, 0x07, 0x07, 0x07, 0x07, 0x07, 0x07, 0x07, 0x07, 0x08, 0x08, 0x08, 0x08,
    0x08, 0x08, 0x08, 0x08, 0x08, 0x08, 0x08, 0x09, 0x09, 0x09, 0x09, 0x09, 0x09, 0x09, 0x09, 0x09,
    0x09, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0A, 0x0B, 0x0B, 0x0B, 0x0B, 0x0B, 0x0B, 0x0B,
    0x0B, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0D, 0x0D, 0x0D, 0x0D, 0x0D, 0x0D, 0x0E,
    0x0E, 0x0E, 0x0E, 0x0E, 0x0E, 0x0E, 0x0F, 0x0F, 0x0F, 0x0F, 0x0F, 0x10, 0x10, 0x10, 0x10, 0x10,
    0x10, 0x11, 0x11, 0x11, 0x11, 0x11, 0x12, 0x12, 0x12, 0x12, 0x12, 0x13, 0x13, 0x13, 0x13, 0x14,
    0x14, 0x14, 0x14, 0x14, 0x15, 0x15, 0x15, 0x15, 0x16, 0x16, 0x16, 0x16, 0x17, 0x17, 0x17, 0x18,
    0x18, 0x18, 0x18, 0x19, 0x19, 0x19, 0x19, 0x1A, 0x1A, 0x1A, 0x1B, 0x1B, 0x1B, 0x1C, 0x1C, 0x1C,
    0x1D, 0x1D, 0x1D, 0x1E, 0x1E, 0x1E, 0x1F, 0x1F, 0x1F, 0x20, 0x20, 0x20, 0x21, 0x21, 0x22, 0x22,
    0x22, 0x23, 0x23, 0x24, 0x24, 0x24, 0x25, 0x25, 0x26, 0x26, 0x27, 0x27, 0x27, 0x28, 0x28, 0x29,
    0x29, 0x2A, 0x2A, 0x2B, 0x2B, 0x2C, 0x2C, 0x2D, 0x2D, 0x2E, 0x2E, 0x2F, 0x2F, 0x30, 0x31, 0x31,
    0x32, 0x32, 0x33, 0x33, 0x34, 0x35, 0x35, 0x36, 0x36, 0x37, 0x38, 0x38, 0x39, 0x3A, 0x3A, 0x3B,
    0x3C, 0x3C, 0x3D, 0x3E, 0x3F, 0x3F, 0x40, 0x41, 0x42, 0x42, 0x43, 0x44, 0x45, 0x45, 0x46, 0x47,
    0x48, 0x49, 0x4A, 0x4A, 0x4B, 0x4C, 0x4D, 0x4E, 0x4F, 0x50, 0x51, 0x52, 0x52, 0x53, 0x54, 0x55,
    0x56, 0x57, 0x58, 0x59, 0x5A, 0x5B, 0x5D, 0x5E, 0x5F, 0x60, 0x61, 0x62, 0x63, 0x64, 0x65, 0x67,
    0x68, 0x69, 0x6A, 0x6B, 0x6D, 0x6E, 0x6F, 0x71, 0x72, 0x73, 0x75, 0x76, 0x77, 0x79, 0x7A, 0x7B,
    0x7D, 0x7E, 0x7F, 0x20, 0x21, 0x21, 0x21, 0x22, 0x22, 0x23, 0x23, 0x23, 0x24, 0x24, 0x25, 0x25,
    0x26, 0x26, 0x26, 0x27, 0x27, 0x28, 0x28, 0x29, 0x29, 0x2A, 0x2A, 0x2B, 0x2B, 0x2C, 0x2C, 0x2D,
    0x2D, 0x2E, 0x2E, 0x2F, 0x2F, 0x30, 0x30, 0x31, 0x31, 0x32, 0x33, 0x33, 0x34, 0x34, 0x35, 0x36,
    0x36, 0x37, 0x37, 0x38, 0x39, 0x39, 0x3A, 0x3B, 0x3B, 0x3C, 0x3D, 0x3E, 0x3E, 0x3F, 0x40, 0x40,
    0x41, 0x42, 0x43, 0x43, 0x44, 0x45, 0x46, 0x47, 0x47, 0x48, 0x49, 0x4A, 0x4B, 0x4C, 0x4D, 0x4D,
    0x4E, 0x4F, 0x50, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x5B, 0x5C, 0x5D,
    0x5E, 0x5F, 0x60, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x69, 0x6A, 0x6B, 0x6C, 0x6D, 0x6F, 0x70,
    0x71, 0x73, 0x74, 0x75, 0x77, 0x78, 0x79, 0x7B, 0x7C, 0x7E, 0x7E, 0x40, 0x41, 0x42, 0x43, 0x43,
    0x44, 0x45, 0x46, 0x47, 0x47, 0x48, 0x49, 0x4A, 0x4B, 0x4C, 0x4C, 0x4D, 0x4E, 0x4F, 0x50, 0x51,
    0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x5B, 0x5C, 0x5D, 0x5E, 0x5F, 0x60, 0x61,
    0x62, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6B, 0x6C, 0x6D, 0x6E, 0x70, 0x71, 0x72, 0x74, 0x75,
    0x76, 0x78, 0x79, 0x7B, 0x7C, 0x7D, 0x7E, 0x40, 0x41, 0x42, 0x42, 0x43, 0x44, 0x45, 0x46, 0x46,
    0x47, 0x48, 0x49, 0x4A, 0x4B, 0x4B, 0x4C, 0x4D, 0x4E, 0x4F, 0x50, 0x51, 0x52, 0x53, 0x54, 0x55,
    0x56, 0x57, 0x58, 0x59, 0x5A, 0x5B, 0x5C, 0x5D, 0x5E, 0x5F, 0x60, 0x61, 0x62, 0x63, 0x65, 0x66,
    0x67, 0x68, 0x69, 0x6A, 0x6C, 0x6D, 0x6E, 0x6F, 0x71, 0x72, 0x73, 0x75, 0x76, 0x77, 0x79, 0x7A,
    0x7C, 0x7D, 0x7E, 0x7F,
];

fn timer_adjust(base: u16, pitch: i32) -> u16 {
    let mut shift: i32 = 0;
    let mut pitch = -pitch;
    while pitch < 0 {
        shift -= 1;
        pitch += 0x300;
    }
    while pitch >= 0x300 {
        shift += 1;
        pitch -= 0x300;
    }
    let mut tmr = base as u64 * (PITCH[pitch as usize] as u64 + 0x10000);
    shift -= 16;
    if shift <= 0 {
        tmr >>= -shift;
    } else if shift < 32 {
        if tmr & (!0u64 << (32 - shift)) != 0 {
            return 0xFFFF;
        }
        tmr <<= shift;
    } else {
        return 0xFFFF;
    }
    tmr.clamp(0x10, 0xFFFF) as u16
}

fn muldiv7(v: i32, mul: u8) -> i32 {
    if mul == 127 {
        v
    } else {
        (v * mul as i32) >> 7
    }
}

const DUTY: [[i16; 8]; 8] = {
    const L: i16 = -0x7FFF;
    const H: i16 = 0x7FFF;
    [
        [L, L, L, L, L, L, L, H],
        [L, L, L, L, L, L, H, H],
        [L, L, L, L, L, H, H, H],
        [L, L, L, L, H, H, H, H],
        [L, L, L, H, H, H, H, H],
        [L, L, H, H, H, H, H, H],
        [L, H, H, H, H, H, H, H],
        [L, L, L, L, L, L, L, L],
    ]
};

// ---------------------------------------------------------------- tracks

#[derive(Clone, Copy, Default)]
struct Override {
    on: bool,
    cmd: u8,
    value: i32,
    extra: i32,
}

#[derive(Clone, Default)]
struct Track {
    allocated: bool,
    note_wait: bool,
    porta: bool,
    tie: bool,
    ended: bool,
    prio: u8,
    pos: usize,
    /// (is a loop, where to go back to).
    stack: [(bool, usize); STACK],
    stack_pos: usize,
    loop_count: [u8; STACK],
    ov: Override,
    last_cmp: bool,
    wait: i32,
    patch: u16,
    porta_key: u8,
    porta_time: u8,
    sweep_pitch: i16,
    vol: u8,
    expr: u8,
    pan: i8,
    bend_range: u8,
    bend: i8,
    transpose: i8,
    a: u8,
    d: u8,
    s: u8,
    r: u8,
    mod_type: u8,
    mod_speed: u8,
    mod_depth: u8,
    mod_range: u8,
    mod_delay: u16,
    upd_vol: bool,
    upd_pan: bool,
    upd_timer: bool,
    upd_mod: bool,
    upd_len: bool,
    /// How many times it has jumped back (looped), for timing.
    loops: u32,
}

impl Track {
    fn clear(&mut self, start: usize, prio: u8) {
        *self = Track {
            allocated: true,
            note_wait: true,
            prio: prio.wrapping_add(64),
            pos: start,
            last_cmp: true,
            porta_key: 60,
            vol: 127,
            expr: 127,
            bend_range: 2,
            a: 0xFF,
            d: 0xFF,
            s: 0xFF,
            r: 0xFF,
            mod_range: 1,
            mod_speed: 16,
            ..Default::default()
        };
    }

    fn any_update(&self) -> bool {
        self.upd_vol || self.upd_pan || self.upd_timer || self.upd_mod || self.upd_len
    }
}

// -------------------------------------------------------------- channels

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Debug)]
enum State {
    #[default]
    None,
    Start,
    Attack,
    Decay,
    Sustain,
    Release,
}

#[derive(Clone, Default)]
struct Channel {
    id: usize,
    // What the sound library will put in the registers.
    cr: u32,
    source: Option<Arc<Swav>>,
    base_timer: u16,
    state: State,
    track: Option<usize>,
    prio: u8,
    manual_sweep: bool,
    upd_vol: bool,
    upd_pan: bool,
    upd_timer: bool,
    pan: i8,
    ext_ampl: i16,
    velocity: i16,
    ext_pan: i8,
    key: u8,
    ampl: i32,
    ext_tune: i32,
    org_key: u8,
    mod_type: u8,
    mod_speed: u8,
    mod_depth: u8,
    mod_range: u8,
    mod_delay: u16,
    mod_delay_cnt: u16,
    mod_counter: u16,
    sweep_len: u32,
    sweep_cnt: u32,
    sweep_pitch: i16,
    attack: u8,
    sustain: u8,
    decay: u16,
    release: u16,
    note_length: i32,
    vol: u16,
    // The registers.
    volume_mul: u8,
    volume_div: u8,
    panning: u8,
    duty: u8,
    repeat: u8,
    format: u8,
    enabled: bool,
    playing: Option<Arc<Swav>>,
    psg_x: u16,
    psg_last: i16,
    psg_count: u32,
    pos: f64,
    step: f64,
    loop_start: usize,
    length: usize,
    total: usize,
}

impl Channel {
    fn set_cr(&mut self, cr: u32) {
        self.volume_mul = (cr & 0x7F) as u8;
        self.volume_div = ((cr >> 8) & 3) as u8;
        self.panning = ((cr >> 16) & 0x7F) as u8;
        self.duty = ((cr >> 24) & 7) as u8;
        self.repeat = ((cr >> 27) & 3) as u8;
        self.format = ((cr >> 29) & 3) as u8;
        self.enabled = cr >> 31 != 0;
    }

    fn clear_cr(&mut self) {
        self.set_cr(0);
    }

    fn release(&mut self) {
        self.note_length = -1;
        self.prio = 1;
        self.state = State::Release;
    }

    fn kill(&mut self) {
        self.state = State::None;
        self.track = None;
        self.prio = 0;
        self.clear_cr();
        self.vol = 0;
        self.note_length = -1;
    }

    fn update_vol(&mut self, t: &Track, master: i16, seq: i16) {
        let v = master as i32 + seq as i32 + cnv_sust(t.vol) as i32 + cnv_sust(t.expr) as i32;
        self.ext_ampl = v.max(-AMPL_K) as i16;
    }

    fn update_tune(&mut self, t: &Track) {
        self.ext_tune = (self.key as i32 - self.org_key as i32) * 64
            + ((t.bend as i32 * t.bend_range as i32) >> 1);
    }

    fn update_mod(&mut self, t: &Track) {
        self.mod_type = t.mod_type;
        self.mod_speed = t.mod_speed;
        self.mod_depth = t.mod_depth;
        self.mod_range = t.mod_range;
        self.mod_delay = t.mod_delay;
    }

    fn update_porta(&mut self, t: &Track) {
        self.manual_sweep = false;
        self.sweep_pitch = t.sweep_pitch;
        self.sweep_cnt = 0;
        if !t.porta {
            self.sweep_len = 0;
            return;
        }
        let diff = (t.porta_key as i32 - self.key as i32) << 22;
        self.sweep_pitch = self.sweep_pitch.wrapping_add((diff >> 16) as i16);
        if t.porta_time == 0 {
            self.sweep_len = self.note_length as u32;
            self.manual_sweep = true;
        } else {
            let sq = t.porta_time as i32 * t.porta_time as i32;
            self.sweep_len = (((self.sweep_pitch as i32).abs() * sq) >> 11) as u32;
        }
    }

    /// The library's update of a channel, 192 times a second.
    fn update(&mut self, rate: u32) {
        if self.state > State::Start && !self.enabled {
            self.kill();
            return;
        }
        let not_sustain = self.state != State::Sustain;
        let start = self.state == State::Start;
        let sweep =
            self.sweep_pitch != 0 && self.sweep_len != 0 && self.sweep_cnt <= self.sweep_len;
        let mut modulate = self.mod_depth != 0;
        let mut vol_upd = self.upd_vol || not_sustain;
        let mut pan_upd = self.upd_pan || start;
        let mut tmr_upd = self.upd_timer || start || sweep;
        let mut mod_param = 0i32;
        match self.state {
            State::None => return,
            State::Start | State::Attack => {
                if self.state == State::Start {
                    self.clear_cr();
                    self.playing = self.source.clone();
                    self.total = self.loop_start + self.length;
                    self.ampl = AMPL_THRESHOLD;
                    self.state = State::Attack;
                }
                let mut new = self.ampl;
                let old = self.ampl >> 7;
                loop {
                    new = new * self.attack as i32 / 256;
                    if new >> 7 != old {
                        break;
                    }
                }
                self.ampl = new;
                if self.ampl == 0 {
                    self.state = State::Decay;
                }
            }
            State::Decay => {
                self.ampl -= self.decay as i32;
                let s = (cnv_sust(self.sustain) as i32) << 7;
                if self.ampl <= s {
                    self.ampl = s;
                    self.state = State::Sustain;
                }
            }
            State::Sustain => {}
            State::Release => {
                self.ampl -= self.release as i32;
                if self.ampl <= AMPL_THRESHOLD {
                    self.kill();
                    return;
                }
            }
        }
        if modulate && self.mod_delay_cnt < self.mod_delay {
            self.mod_delay_cnt += 1;
            modulate = false;
        }
        if modulate {
            match self.mod_type {
                0 => tmr_upd = true,
                1 => vol_upd = true,
                2 => pan_upd = true,
                _ => {}
            }
            mod_param = cnv_sine((self.mod_counter >> 8) as i32)
                * self.mod_range as i32
                * self.mod_depth as i32;
            if self.mod_type == 1 {
                mod_param = ((mod_param as i64 * 60) >> 14) as i32;
            } else {
                mod_param >>= 8;
            }
            let mut c = self.mod_counter as u32 + ((self.mod_speed as u32) << 6);
            while c >= 0x8000 {
                c -= 0x8000;
            }
            self.mod_counter = c as u16;
        }
        if tmr_upd {
            let mut adj = self.ext_tune;
            if modulate && self.mod_type == 0 {
                adj += mod_param;
            }
            if sweep {
                let (len, cnt) = (self.sweep_len as i64, self.sweep_cnt as i64);
                adj += (self.sweep_pitch as i64 * (len - cnt) / len) as i32;
                if !self.manual_sweep {
                    self.sweep_cnt += 1;
                }
            }
            let mut tmr = self.base_timer;
            if adj != 0 {
                tmr = timer_adjust(tmr, adj);
            }
            self.step = ARM7_CLOCK / (rate as f64 * 2.0) / tmr.max(1) as f64;
            self.upd_timer = false;
        }
        if vol_upd || pan_upd {
            let mut cr = self.cr;
            if vol_upd {
                let mut v = (self.ampl >> 7) + self.ext_ampl as i32 + self.velocity as i32;
                if modulate && self.mod_type == 1 {
                    v += mod_param;
                }
                v = (v + AMPL_K).clamp(0, AMPL_K);
                cr &= !(0x7F | (3 << 8));
                cr |= VOLUME[v as usize] as u32;
                if v < AMPL_K - 240 {
                    cr |= 3 << 8;
                } else if v < AMPL_K - 120 {
                    cr |= 2 << 8;
                } else if v < AMPL_K - 60 {
                    cr |= 1 << 8;
                }
                let div = match (cr >> 8) & 3 {
                    3 => 4,
                    d => d,
                };
                self.vol = (((cr & 0x7F) << 4) >> div) as u16;
                self.upd_vol = false;
            }
            if pan_upd {
                let mut p = self.pan as i32 + self.ext_pan as i32;
                if modulate && self.mod_type == 2 {
                    p += mod_param;
                }
                p = (p + 64).clamp(0, 127);
                cr &= !(0x7F << 16);
                cr |= (p as u32) << 16;
                self.upd_pan = false;
            }
            self.cr = cr;
            self.set_cr(cr);
        }
    }

    /// The sample at `i`, looping as the sample does.
    fn at(&self, s: &Swav, i: usize) -> i32 {
        let i = if i >= self.total && self.repeat == 1 && self.length > 0 {
            self.loop_start + (i - self.loop_start) % self.length
        } else {
            i.min(self.total.saturating_sub(1))
        };
        s.data.get(i).copied().unwrap_or(0) as i32
    }

    /// The channel's next output sample, before its volume.
    fn sample(&mut self) -> i32 {
        if self.pos < 0.0 {
            self.pos += self.step;
            return 0;
        }
        let out = if self.format != 3 {
            match &self.playing {
                Some(s) => {
                    let i = self.pos as usize;
                    let f = self.pos - i as f64;
                    let (a, b) = (self.at(s, i), self.at(s, i + 1));
                    a + ((b - a) as f64 * f) as i32
                }
                None => 0,
            }
        } else if self.id < 8 {
            0
        } else if self.id < 14 {
            DUTY[self.duty as usize][self.pos as usize & 7] as i32
        } else {
            let now = self.pos as u32;
            while self.psg_count < now {
                if self.psg_x & 1 != 0 {
                    self.psg_x = (self.psg_x >> 1) ^ 0x6000;
                    self.psg_last = -0x7FFF;
                } else {
                    self.psg_x >>= 1;
                    self.psg_last = 0x7FFF;
                }
                self.psg_count += 1;
            }
            self.psg_last as i32
        };
        self.pos += self.step;
        if self.format != 3 && self.pos >= self.total as f64 {
            if self.repeat == 1 && self.length > 0 {
                while self.pos >= self.total as f64 {
                    self.pos -= self.length as f64;
                }
            } else {
                self.kill();
            }
        }
        out
    }
}

// ---------------------------------------------------------------- player

/// What a note is played on.
#[derive(Debug, Clone)]
pub enum Voice {
    Square,
    Noise,
    /// A sample, `root` the key it plays at its own pitch; `kit` when the
    /// program is a drum kit (an instrument for each key).
    Sample {
        swav: Arc<Swav>,
        root: u8,
        kit: bool,
    },
}

/// What the player did, for finding the notes.
#[derive(Debug, Clone)]
pub enum Event {
    /// A note started on a channel, `ms` in.
    On {
        ms: f64,
        track: usize,
        channel: usize,
        key: u8,
        velocity: u8,
        voice: Voice,
    },
    /// A channel's note was let go of (or cut).
    Off { ms: f64, channel: usize },
}

/// The sound library playing one sequence.
pub struct Player {
    song: Song,
    tempo: u16,
    tempo_count: i32,
    master_vol: i16,
    seq_vol: i16,
    track_ids: Vec<usize>,
    tracks: Vec<Track>,
    channels: Vec<Channel>,
    vars: [i16; 32],
    rng: u32,
    rate: u32,
    ticks: u64,
    /// When set, what the player does is logged here.
    pub log: Option<Vec<Event>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Alloc {
    Pcm,
    Psg,
    Noise,
}

impl Player {
    pub fn new(song: Song, rate: u32) -> Player {
        let mut p = Player {
            seq_vol: cnv_scale(song.volume),
            song,
            tempo: 120,
            tempo_count: 0,
            master_vol: 0,
            track_ids: Vec::new(),
            tracks: vec![Track::default(); MAX_TRACKS],
            channels: (0..16)
                .map(|id| Channel {
                    id,
                    sustain: 0x7F,
                    release: 0xFFFF,
                    note_length: -1,
                    ..Default::default()
                })
                .collect(),
            vars: [-1; 32],
            rng: 0x1234_5678,
            rate,
            ticks: 0,
            log: None,
        };
        p.tracks[0].clear(0, 0);
        p.track_ids.push(0);
        p.timer();
        p
    }

    fn random(&mut self) -> u16 {
        self.rng = self.rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.rng >> 16) as u16
    }

    fn alloc_channel(&mut self, kind: Alloc, prio: u8) -> Option<usize> {
        const PCM: [usize; 16] = [4, 5, 6, 7, 2, 0, 3, 1, 8, 9, 10, 11, 14, 12, 15, 13];
        const PSG: [usize; 6] = [8, 9, 10, 11, 12, 13];
        const NOISE: [usize; 2] = [14, 15];
        let list: &[usize] = match kind {
            Alloc::Pcm => &PCM,
            Alloc::Psg => &PSG,
            Alloc::Noise => &NOISE,
        };
        let mut cur: Option<usize> = None;
        for &n in list {
            if self.song.channels & (1 << n) == 0 {
                continue;
            }
            if let Some(c) = cur {
                let (this, best) = (&self.channels[n], &self.channels[c]);
                if this.prio >= best.prio && (this.prio != best.prio || best.vol <= this.vol) {
                    continue;
                }
            }
            cur = Some(n);
        }
        let c = cur?;
        if prio < self.channels[c].prio {
            return None;
        }
        self.channels[c].note_length = -1;
        self.channels[c].vol = 0x7FF;
        Some(c)
    }

    fn alloc_track(&mut self) -> Option<usize> {
        let i = self.tracks.iter().position(|t| !t.allocated)?;
        self.tracks[i] = Track {
            allocated: true,
            ..Default::default()
        };
        Some(i)
    }

    fn note_on(&mut self, t: usize, key: u8, vel: u8, len: i32) -> Option<usize> {
        let bank = self.song.bank.clone();
        let entry = bank.entries.get(self.tracks[t].patch as usize)?;
        let mut record = entry.record as u16;
        let mut def: Option<&Inst> = None;
        if record == 16 {
            let (first, last) = (entry.insts.first()?, entry.insts.last()?);
            if !(first.low <= key && key <= last.high) {
                return None;
            }
            def = entry.insts.get((key - first.low) as usize);
            record = def?.record;
        } else if record == 17 {
            def = Some(entry.insts.iter().find(|i| key <= i.high)?);
            record = def?.record;
        }
        if record == 0 {
            return None;
        }
        let def = *def.or(entry.insts.first())?;
        let kit = entry.record == 16;
        let mut voice = Voice::Square;
        let c = match record {
            1 => {
                let swav = bank
                    .wave_arcs
                    .get(def.swar as usize)?
                    .get(def.swav as usize)?
                    .clone()?;
                let c = self.alloc_channel(Alloc::Pcm, self.tracks[t].prio)?;
                let ch = &mut self.channels[c];
                // Looping or one-shot, 16-bit (once decoded), enabled.
                ch.cr = (if swav.looped { 1 << 27 } else { 1 << 28 }) | (1 << 29) | (1 << 31);
                ch.base_timer = swav.timer;
                ch.loop_start = swav.loop_start;
                ch.length = swav.length;
                voice = Voice::Sample {
                    swav: swav.clone(),
                    root: def.note,
                    kit,
                };
                ch.source = Some(swav);
                ch.pos = -3.0;
                c
            }
            2 | 3 => {
                let noise = record == 3;
                if noise {
                    voice = Voice::Noise;
                }
                let c = self.alloc_channel(
                    if noise { Alloc::Noise } else { Alloc::Psg },
                    self.tracks[t].prio,
                )?;
                let ch = &mut self.channels[c];
                ch.cr = (3 << 29) | (1 << 31);
                if !noise {
                    ch.cr |= ((def.swav & 7) as u32) << 24;
                }
                // Key 60 (C4).
                ch.base_timer = (0x100_0000 / (262 * 8)) as u16;
                ch.source = None;
                ch.pos = -1.0;
                ch.psg_x = 0x7FFF;
                ch.psg_count = 0;
                c
            }
            _ => return None,
        };
        let tr = self.tracks[t].clone();
        let (master, seq) = (self.master_vol, self.seq_vol);
        let ch = &mut self.channels[c];
        ch.state = State::Start;
        ch.track = Some(t);
        ch.upd_vol = false;
        ch.upd_pan = false;
        ch.upd_timer = false;
        ch.prio = tr.prio;
        ch.key = key;
        ch.org_key = def.note;
        ch.velocity = cnv_sust(vel);
        ch.pan = (def.pan as i8).wrapping_sub(64);
        ch.mod_delay_cnt = 0;
        ch.mod_counter = 0;
        ch.note_length = len;
        ch.attack = cnv_attack(if tr.a == 0xFF { def.attack } else { tr.a });
        ch.decay = cnv_fall(if tr.d == 0xFF { def.decay } else { tr.d });
        ch.sustain = if tr.s == 0xFF { def.sustain } else { tr.s };
        ch.release = cnv_fall(if tr.r == 0xFF { def.release } else { tr.r });
        ch.update_vol(&tr, master, seq);
        ch.ext_pan = tr.pan;
        ch.update_tune(&tr);
        ch.update_mod(&tr);
        ch.update_porta(&tr);
        self.tracks[t].porta_key = key;
        let ms = self.now_ms();
        if let Some(log) = &mut self.log {
            log.push(Event::On {
                ms,
                track: t,
                channel: c,
                key,
                velocity: vel,
                voice,
            });
        }
        Some(c)
    }

    /// How far into the song the player is, ms.
    pub fn now_ms(&self) -> f64 {
        self.ticks as f64 * TICK_SECONDS * 1000.0
    }

    fn note_on_tie(&mut self, t: usize, key: u8, vel: u8) {
        let found = self
            .channels
            .iter()
            .position(|c| c.state > State::None && c.track == Some(t) && c.state != State::Release);
        let Some(c) = found else {
            self.note_on(t, key, vel, -1);
            return;
        };
        let tr = self.tracks[t].clone();
        let (master, seq) = (self.master_vol, self.seq_vol);
        let ch = &mut self.channels[c];
        ch.upd_vol = false;
        ch.upd_pan = false;
        ch.prio = tr.prio;
        ch.key = key;
        ch.velocity = cnv_sust(vel);
        ch.mod_delay_cnt = 0;
        ch.mod_counter = 0;
        ch.update_vol(&tr, master, seq);
        ch.update_tune(&tr);
        ch.update_mod(&tr);
        ch.update_porta(&tr);
        ch.upd_timer = true;
        self.tracks[t].porta_key = key;
    }

    fn release_all(&mut self, t: usize) {
        for c in &mut self.channels {
            if c.state > State::None && c.track == Some(t) && c.state != State::Release {
                c.release();
            }
        }
    }

    fn rd8(&self, pos: &mut usize) -> u8 {
        let b = self.song.data.get(*pos).copied().unwrap_or(0xFF);
        *pos += 1;
        b
    }
    fn rd16(&self, pos: &mut usize) -> u16 {
        self.rd8(pos) as u16 | (self.rd8(pos) as u16) << 8
    }
    fn rd24(&self, pos: &mut usize) -> usize {
        self.rd8(pos) as usize | (self.rd8(pos) as usize) << 8 | (self.rd8(pos) as usize) << 16
    }
    fn rdvl(&self, pos: &mut usize) -> i32 {
        let mut x: i32 = 0;
        for _ in 0..4 {
            let d = self.rd8(pos);
            x = (x << 7) | (d & 0x7F) as i32;
            if d & 0x80 == 0 {
                break;
            }
        }
        x
    }

    /// An argument, or the value a Random or FromVariable command gave.
    fn arg(&self, t: usize, pos: &mut usize, read: fn(&Player, &mut usize) -> i32) -> i32 {
        let ov = self.tracks[t].ov;
        if ov.on {
            ov.value
        } else {
            read(self, pos)
        }
    }

    fn arg_extra(&self, t: usize, pos: &mut usize) -> i32 {
        let ov = self.tracks[t].ov;
        if ov.on {
            ov.extra
        } else {
            self.rd8(pos) as i32
        }
    }

    /// How many bytes a command's arguments take (for skipping one).
    fn arg_bytes(cmd: u8) -> (usize, bool, bool) {
        // (bytes, then a variable-length number, an extra byte maybe)
        match cmd {
            0..=0x7F => (1, true, false),
            0x80 | 0x81 => (0, true, false),
            0xC0..=0xD7 => (1, false, false),
            0xFE | 0xE1 | 0xE3 | 0xE0 => (2, false, false),
            0x94 | 0x95 | 0xB0..=0xB6 | 0xB8..=0xBD => (3, false, false),
            0x93 => (4, false, false),
            0xA1 => (1, false, true),
            0xA0 => (4, false, true),
            _ => (0, false, false),
        }
    }

    fn run_track(&mut self, t: usize) {
        self.tracks[t].upd_len = true;
        if self.tracks[t].ended {
            return;
        }
        if self.tracks[t].wait > 0 {
            self.tracks[t].wait -= 1;
            if self.tracks[t].wait > 0 {
                return;
            }
        }
        let mut pos = self.tracks[t].pos;
        let mut guard = 0;
        while self.tracks[t].wait == 0 {
            guard += 1;
            if guard > 10_000 || pos >= self.song.data.len() {
                self.tracks[t].ended = true;
                break;
            }
            let ov = self.tracks[t].ov;
            let cmd = if ov.on { ov.cmd } else { self.rd8(&mut pos) };
            if cmd < 0x80 {
                let key = (cmd as i32 + self.tracks[t].transpose as i32) as u8;
                let vel = self.arg_extra(t, &mut pos) as u8;
                let len = self.arg(t, &mut pos, Player::rdvl);
                if self.tracks[t].note_wait {
                    self.tracks[t].wait = len;
                }
                if self.tracks[t].tie {
                    self.note_on_tie(t, key, vel);
                } else {
                    self.note_on(t, key, vel, len);
                }
            } else {
                self.command(t, cmd, &mut pos);
                if self.tracks[t].ended {
                    break;
                }
            }
            if cmd != 0xA0 && cmd != 0xA1 {
                self.tracks[t].ov.on = false;
            }
        }
        self.tracks[t].pos = pos;
    }

    fn command(&mut self, t: usize, cmd: u8, pos: &mut usize) {
        let u8arg = |p: &Player, pos: &mut usize| p.rd8(pos) as i32;
        let u16arg = |p: &Player, pos: &mut usize| p.rd16(pos) as i32;
        match cmd {
            0x93 => {
                let _num = self.rd8(pos);
                let at = self.rd24(pos);
                if let Some(n) = self.alloc_track() {
                    self.tracks[n].clear(at, 0);
                    self.track_ids.push(n);
                }
            }
            0x80 => self.tracks[t].wait = self.arg(t, pos, Player::rdvl),
            0x81 => self.tracks[t].patch = self.arg(t, pos, Player::rdvl) as u16,
            0x94 => {
                let here = *pos - 1;
                let to = self.rd24(pos);
                if to <= here {
                    self.tracks[t].loops += 1;
                }
                *pos = to;
            }
            0x95 => {
                let to = self.rd24(pos);
                let tr = &mut self.tracks[t];
                if tr.stack_pos < STACK {
                    tr.stack[tr.stack_pos] = (false, *pos);
                    tr.stack_pos += 1;
                    *pos = to;
                }
            }
            0xFD => {
                let tr = &mut self.tracks[t];
                if tr.stack_pos > 0 && !tr.stack[tr.stack_pos - 1].0 {
                    tr.stack_pos -= 1;
                    *pos = tr.stack[tr.stack_pos].1;
                }
            }
            0xC0 => {
                self.tracks[t].pan = (self.arg(t, pos, u8arg) - 64) as i8;
                self.tracks[t].upd_pan = true;
            }
            0xC1 => {
                self.tracks[t].vol = self.arg(t, pos, u8arg) as u8;
                self.tracks[t].upd_vol = true;
            }
            0xC2 => {
                self.master_vol = cnv_sust(self.arg(t, pos, u8arg) as u8);
                for &i in &self.track_ids {
                    self.tracks[i].upd_vol = true;
                }
            }
            0xC6 => self.tracks[t].prio = self.rd8(pos),
            0xC7 => self.tracks[t].note_wait = self.rd8(pos) != 0,
            0xC8 => {
                self.tracks[t].tie = self.rd8(pos) != 0;
                self.release_all(t);
            }
            0xD5 => {
                self.tracks[t].expr = self.arg(t, pos, u8arg) as u8;
                self.tracks[t].upd_vol = true;
            }
            0xE1 => self.tempo = self.rd16(pos),
            0xFF => self.tracks[t].ended = true,
            0xD4 => {
                let n = self.arg(t, pos, u8arg) as u8;
                let tr = &mut self.tracks[t];
                if tr.stack_pos < STACK {
                    tr.loop_count[tr.stack_pos] = n;
                    tr.stack[tr.stack_pos] = (true, *pos);
                    tr.stack_pos += 1;
                }
            }
            0xFC => {
                let tr = &mut self.tracks[t];
                if tr.stack_pos > 0 && tr.stack[tr.stack_pos - 1].0 {
                    let k = tr.stack_pos - 1;
                    let prev = tr.loop_count[k];
                    if prev == 0 {
                        // Forever: a loop of the song.
                        tr.loops += 1;
                        *pos = tr.stack[k].1;
                    } else {
                        tr.loop_count[k] -= 1;
                        if tr.loop_count[k] != 0 {
                            *pos = tr.stack[k].1;
                        } else {
                            tr.stack_pos -= 1;
                        }
                    }
                }
            }
            0xC3 => self.tracks[t].transpose = self.arg(t, pos, u8arg) as i8,
            0xC4 => {
                self.tracks[t].bend = self.arg(t, pos, u8arg) as i8;
                self.tracks[t].upd_timer = true;
            }
            0xC5 => {
                self.tracks[t].bend_range = self.rd8(pos);
                self.tracks[t].upd_timer = true;
            }
            0xD0 => self.tracks[t].a = self.arg(t, pos, u8arg) as u8,
            0xD1 => self.tracks[t].d = self.arg(t, pos, u8arg) as u8,
            0xD2 => self.tracks[t].s = self.arg(t, pos, u8arg) as u8,
            0xD3 => self.tracks[t].r = self.arg(t, pos, u8arg) as u8,
            0xC9 => {
                let k = self.rd8(pos) as i32 + self.tracks[t].transpose as i32;
                self.tracks[t].porta_key = k as u8;
                self.tracks[t].porta = true;
            }
            0xCE => self.tracks[t].porta = self.rd8(pos) != 0,
            0xCF => self.tracks[t].porta_time = self.arg(t, pos, u8arg) as u8,
            0xE3 => {
                self.tracks[t].sweep_pitch = self.arg(t, pos, u16arg) as i16;
                self.tracks[t].porta = true;
            }
            0xCA => {
                self.tracks[t].mod_depth = self.arg(t, pos, u8arg) as u8;
                self.tracks[t].upd_mod = true;
            }
            0xCB => {
                self.tracks[t].mod_speed = self.arg(t, pos, u8arg) as u8;
                self.tracks[t].upd_mod = true;
            }
            0xCC => {
                self.tracks[t].mod_type = self.rd8(pos);
                self.tracks[t].upd_mod = true;
            }
            0xCD => {
                self.tracks[t].mod_range = self.rd8(pos);
                self.tracks[t].upd_mod = true;
            }
            0xE0 => {
                self.tracks[t].mod_delay = self.arg(t, pos, u16arg) as u16;
                self.tracks[t].upd_mod = true;
            }
            0xA0 => {
                let c = self.rd8(pos);
                let mut ov = Override {
                    on: true,
                    cmd: c,
                    ..Default::default()
                };
                if (0xB0..=0xBD).contains(&c) || c < 0x80 {
                    ov.extra = self.rd8(pos) as i32;
                }
                let lo = self.rd16(pos) as i16 as i32;
                let hi = self.rd16(pos) as i16 as i32;
                let span = (hi - lo + 1).max(1);
                ov.value = (self.random() as i32 % span) + lo;
                self.tracks[t].ov = ov;
            }
            0xA1 => {
                let c = self.rd8(pos);
                let mut ov = Override {
                    on: true,
                    cmd: c,
                    ..Default::default()
                };
                if (0xB0..=0xBD).contains(&c) || c < 0x80 {
                    ov.extra = self.rd8(pos) as i32;
                }
                ov.value = self.vars[(self.rd8(pos) & 31) as usize] as i32;
                self.tracks[t].ov = ov;
            }
            0xB0..=0xB6 => {
                let var = (self.arg_extra(t, pos) & 31) as usize;
                let v = self.arg(t, pos, u16arg) as i16;
                let old = self.vars[var];
                self.vars[var] = match cmd {
                    0xB0 => v,
                    0xB1 => old.wrapping_add(v),
                    0xB2 => old.wrapping_sub(v),
                    0xB3 => old.wrapping_mul(v),
                    0xB4 if v != 0 => old.wrapping_div(v),
                    0xB4 => old,
                    0xB5 if v < 0 => old >> (v as i32).unsigned_abs().min(15),
                    0xB5 => old.wrapping_shl(v as u32),
                    _ => {
                        let r = self.random() as i32;
                        if v < 0 {
                            -(r % (-(v as i32) + 1)) as i16
                        } else {
                            (r % (v as i32 + 1)) as i16
                        }
                    }
                };
            }
            0xB8..=0xBD => {
                let var = (self.arg_extra(t, pos) & 31) as usize;
                let v = self.arg(t, pos, u16arg) as i16;
                let a = self.vars[var];
                self.tracks[t].last_cmp = match cmd {
                    0xB8 => a == v,
                    0xB9 => a >= v,
                    0xBA => a > v,
                    0xBB => a <= v,
                    0xBC => a < v,
                    _ => a != v,
                };
            }
            0xA2 => {
                if !self.tracks[t].last_cmp {
                    let next = self.rd8(pos);
                    let (mut n, vl, extra) = Self::arg_bytes(next);
                    if extra {
                        let e = self.rd8(pos);
                        if (0xB0..=0xBD).contains(&e) || e < 0x80 {
                            n += 1;
                        }
                    }
                    *pos += n;
                    if vl {
                        self.rdvl(pos);
                    }
                }
            }
            c => *pos += Self::arg_bytes(c).0,
        }
    }

    fn run(&mut self) {
        while self.tempo_count >= 240 {
            self.tempo_count -= 240;
            for i in 0..self.track_ids.len() {
                let t = self.track_ids[i];
                self.run_track(t);
            }
        }
        self.tempo_count += self.tempo as i32;
    }

    fn update_tracks(&mut self) {
        let (master, seq) = (self.master_vol, self.seq_vol);
        for c in 0..16 {
            let Some(t) = self.channels[c].track else {
                continue;
            };
            let tr = &self.tracks[t];
            if !tr.any_update() {
                continue;
            }
            let tr = tr.clone();
            let ch = &mut self.channels[c];
            if tr.upd_len && ch.state > State::Start {
                if ch.state < State::Release {
                    ch.note_length -= 1;
                    if ch.note_length == 0 {
                        ch.release();
                    }
                }
                if ch.manual_sweep && ch.sweep_cnt < ch.sweep_len {
                    ch.sweep_cnt += 1;
                }
            }
            if tr.upd_vol {
                ch.update_vol(&tr, master, seq);
                ch.upd_vol = true;
            }
            if tr.upd_pan {
                ch.ext_pan = tr.pan;
                ch.upd_pan = true;
            }
            if tr.upd_timer {
                ch.update_tune(&tr);
                ch.upd_timer = true;
            }
            if tr.upd_mod {
                let (old, new) = (ch.mod_type, tr.mod_type);
                ch.update_mod(&tr);
                if old != new {
                    for ty in [old, new] {
                        match ty {
                            0 => ch.upd_timer = true,
                            2 => ch.upd_pan = true,
                            _ => ch.upd_vol = true,
                        }
                    }
                }
            }
        }
        for t in &mut self.tracks {
            t.upd_vol = false;
            t.upd_pan = false;
            t.upd_timer = false;
            t.upd_mod = false;
            t.upd_len = false;
        }
    }

    /// The library's update, 192 times a second.
    pub fn timer(&mut self) {
        let before: Vec<State> = self.channels.iter().map(|c| c.state).collect();
        self.update_tracks();
        let rate = self.rate;
        for c in &mut self.channels {
            c.update(rate);
        }
        self.run();
        self.ticks += 1;
        let ms = self.now_ms();
        if let Some(log) = &mut self.log {
            for (c, was) in before.into_iter().enumerate() {
                let now = self.channels[c].state;
                let held = |s: State| s > State::None && s < State::Release;
                if held(was) && !held(now) {
                    log.push(Event::Off { ms, channel: c });
                }
            }
        }
    }

    /// Mixes one stereo sample.
    fn mix(&mut self) -> (i32, i32) {
        let (mut l, mut r) = (0, 0);
        for c in &mut self.channels {
            if c.state == State::None {
                continue;
            }
            let s = c.sample();
            let shift = if c.volume_div == 3 { 4 } else { c.volume_div };
            let s = muldiv7(s, c.volume_mul) >> shift;
            l += muldiv7(s, 127 - c.panning);
            r += muldiv7(s, c.panning);
        }
        (l, r)
    }

    /// Whether every track has ended, or (ended or not) looped `n` times.
    pub fn done(&self, loops: u32) -> (bool, bool) {
        let live: Vec<&Track> = self.track_ids.iter().map(|&i| &self.tracks[i]).collect();
        let ended = live.iter().all(|t| t.ended);
        let looped = !ended && live.iter().all(|t| t.ended || t.loops >= loops);
        (ended, looped)
    }
}

/// How long a song plays, and its fade, ms: a song that loops plays its
/// loop as many times as vgmstream's formats do, then fades; one that
/// ends stops (after its last notes' release).
pub fn length_ms(song: &Song, opts: &DecodeOptions) -> (u64, u64) {
    let mut p = Player::new(song.clone(), 32_000);
    let loops = opts.loops.round().max(1.0) as u32;
    let max_ticks = (600.0 / TICK_SECONDS) as u64;
    for tick in 0..max_ticks {
        p.timer();
        let (ended, looped) = p.done(loops);
        let ms = (tick as f64 * TICK_SECONDS * 1000.0) as u64;
        if ended {
            return (ms + 1000, 0);
        }
        if looped {
            return (ms, opts.fade_ms);
        }
    }
    (opts.default_length_ms, opts.fade_ms)
}

/// The player as an [`super::timed::Engine`].
pub struct Engine {
    song: Song,
    player: Player,
    rate: u32,
    until_tick: f64,
}

impl Engine {
    pub fn new(song: Song, rate: u32) -> Engine {
        Engine {
            player: Player::new(song.clone(), rate),
            song,
            rate,
            until_tick: TICK_SECONDS,
        }
    }
}

impl super::timed::Engine for Engine {
    fn rate(&self) -> u32 {
        self.rate
    }

    fn render(&mut self, out: &mut [i16]) -> Result<()> {
        let dt = 1.0 / self.rate as f64;
        for f in out.as_chunks_mut::<2>().0 {
            let (l, r) = self.player.mix();
            f[0] = l.clamp(-32768, 32767) as i16;
            f[1] = r.clamp(-32768, 32767) as i16;
            self.until_tick -= dt;
            if self.until_tick <= 0.0 {
                self.player.timer();
                self.until_tick += TICK_SECONDS;
            }
        }
        Ok(())
    }

    fn restart(&mut self) -> Result<()> {
        *self = Engine::new(self.song.clone(), self.rate);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timers() {
        assert_eq!(timer_adjust(1000, 0), 1000);
        // An octave up halves the timer; a semitone is 64 steps.
        assert_eq!(timer_adjust(1000, 768), 500);
        assert_eq!(timer_adjust(1000, -768), 2000);
        assert!((timer_adjust(10000, 64) as f64 - 10000.0 / 2f64.powf(1.0 / 12.0)).abs() < 2.0);
    }
}
