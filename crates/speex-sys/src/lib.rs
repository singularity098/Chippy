//! The parts of libspeex's decoder Chippy uses.
#![allow(non_camel_case_types)]

use std::os::raw::{c_char, c_int, c_void};

/// libspeex's bit reader (`SpeexBits`).
#[repr(C)]
pub struct SpeexBits {
    pub chars: *mut c_char,
    pub nb_bits: c_int,
    pub char_ptr: c_int,
    pub bit_ptr: c_int,
    pub owner: c_int,
    pub overflow: c_int,
    pub buf_size: c_int,
    pub reserved1: c_int,
    pub reserved2: *mut c_void,
}

/// A handler for in-band requests (`SpeexCallback`).
#[repr(C)]
pub struct SpeexCallback {
    pub callback_id: c_int,
    pub func: Option<unsafe extern "C" fn(*mut SpeexBits, *mut c_void, *mut c_void) -> c_int>,
    pub data: *mut c_void,
    pub reserved1: *mut c_void,
    pub reserved2: c_int,
}

/// An opaque `SpeexMode`.
#[repr(C)]
pub struct SpeexMode {
    _private: [u8; 0],
}

pub const SPEEX_SET_ENH: c_int = 0;
pub const SPEEX_GET_FRAME_SIZE: c_int = 3;
pub const SPEEX_SET_HANDLER: c_int = 20;
pub const SPEEX_SET_SAMPLING_RATE: c_int = 24;
pub const SPEEX_RESET_STATE: c_int = 26;
pub const SPEEX_GET_LOOKAHEAD: c_int = 39;
pub const SPEEX_INBAND_STEREO: c_int = 9;
pub const SPEEX_NB_MODES: c_int = 3;

extern "C" {
    pub fn speex_lib_get_mode(mode: c_int) -> *const SpeexMode;
    pub fn speex_decoder_init(mode: *const SpeexMode) -> *mut c_void;
    pub fn speex_decoder_destroy(state: *mut c_void);
    pub fn speex_decoder_ctl(state: *mut c_void, request: c_int, ptr: *mut c_void) -> c_int;
    /// 0: a frame decoded; -1: the end of the stream; -2: corrupt.
    pub fn speex_decode(state: *mut c_void, bits: *mut SpeexBits, out: *mut f32) -> c_int;

    pub fn speex_bits_init(bits: *mut SpeexBits);
    pub fn speex_bits_destroy(bits: *mut SpeexBits);
    pub fn speex_bits_read_from(bits: *mut SpeexBits, bytes: *const c_char, len: c_int);
    pub fn speex_bits_remaining(bits: *mut SpeexBits) -> c_int;

    /// Returns a `SpeexStereoState`.
    pub fn speex_stereo_state_init() -> *mut c_void;
    pub fn speex_stereo_state_destroy(stereo: *mut c_void);
    /// Spreads `frame_size` mono samples in `data` over two channels, in
    /// place (`data` holds `2 * frame_size`).
    pub fn speex_decode_stereo(data: *mut f32, frame_size: c_int, stereo: *mut c_void);
    pub fn speex_encode_stereo(data: *mut f32, frame_size: c_int, bits: *mut SpeexBits);

    // The encoder (Chippy's tests make Speex files with it).
    pub fn speex_encoder_init(mode: *const SpeexMode) -> *mut c_void;
    pub fn speex_encoder_destroy(state: *mut c_void);
    pub fn speex_encode(state: *mut c_void, input: *mut f32, bits: *mut SpeexBits) -> c_int;
    pub fn speex_bits_reset(bits: *mut SpeexBits);
    pub fn speex_bits_write(bits: *mut SpeexBits, bytes: *mut c_char, max_len: c_int) -> c_int;

    pub fn speex_std_stereo_request_handler(
        bits: *mut SpeexBits,
        state: *mut c_void,
        data: *mut c_void,
    ) -> c_int;
}
