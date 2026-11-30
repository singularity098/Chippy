//! Raw bindings to Chippy's ymfm shim (shim.cpp): Yamaha FM chips written
//! to register by register, rendering stereo at their own rate.
#![allow(non_camel_case_types)]

use std::os::raw::c_int;

#[repr(C)]
pub struct chippy_ymfm {
    _private: [u8; 0],
}

// Chip types (as S98 numbers them, then the others).
pub const YM2149: c_int = 1;
pub const YM2203: c_int = 2;
pub const YM2612: c_int = 3;
pub const YM2608: c_int = 4;
pub const YM2151: c_int = 5;
pub const YM2413: c_int = 6;
pub const YM3526: c_int = 7;
pub const YM3812: c_int = 8;
pub const YMF262: c_int = 9;
pub const YM2610: c_int = 10;
pub const YM2610B: c_int = 11;
pub const Y8950: c_int = 12;

// Memory classes.
pub const ADPCM_A: c_int = 1;
pub const ADPCM_B: c_int = 2;

extern "C" {
    pub fn chippy_ymfm_new(kind: c_int, clock: u32) -> *mut chippy_ymfm;
    pub fn chippy_ymfm_free(c: *mut chippy_ymfm);
    pub fn chippy_ymfm_rate(c: *mut chippy_ymfm) -> u32;
    pub fn chippy_ymfm_reset(c: *mut chippy_ymfm);
    pub fn chippy_ymfm_write(c: *mut chippy_ymfm, port: u32, reg: u8, data: u8);
    pub fn chippy_ymfm_generate(c: *mut chippy_ymfm, stereo: *mut i32, frames: u32);
    pub fn chippy_ymfm_set_memory(
        c: *mut chippy_ymfm,
        access: c_int,
        offset: u32,
        data: *const u8,
        len: usize,
    );
    pub fn chippy_ymfm_clear_memory(c: *mut chippy_ymfm, access: c_int);
}
