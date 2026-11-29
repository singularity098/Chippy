//! Raw bindings to Chippy's AdPlug shim (shim.cpp): AdLib (OPL2/OPL3)
//! music played through Nuked OPL3.
#![allow(non_camel_case_types)]

use std::os::raw::{c_char, c_float, c_int, c_short, c_uint, c_ulong, c_void};

#[repr(C)]
pub struct chippy_adplug {
    _private: [u8; 0],
}

/// Asks for the file `name`, answered with [`chippy_adplug_sink_put`];
/// returns 0 when there is no such file.
pub type chippy_adplug_read_fn =
    unsafe extern "C" fn(user: *mut c_void, name: *const c_char, sink: *mut c_void) -> c_int;

extern "C" {
    pub fn chippy_adplug_sink_put(sink: *mut c_void, data: *const u8, len: usize);
    pub fn chippy_adplug_open(
        path: *const c_char,
        rate: c_uint,
        read: Option<chippy_adplug_read_fn>,
        user: *mut c_void,
    ) -> *mut chippy_adplug;
    pub fn chippy_adplug_close(a: *mut chippy_adplug);
    pub fn chippy_adplug_default_subsong(a: *mut chippy_adplug) -> c_uint;
    pub fn chippy_adplug_subsongs(a: *mut chippy_adplug) -> c_uint;
    pub fn chippy_adplug_rewind(a: *mut chippy_adplug, subsong: c_int);
    pub fn chippy_adplug_update(a: *mut chippy_adplug) -> c_int;
    pub fn chippy_adplug_refresh(a: *mut chippy_adplug) -> c_float;
    pub fn chippy_adplug_render(a: *mut chippy_adplug, out: *mut c_short, frames: c_int);
    pub fn chippy_adplug_text(
        a: *mut chippy_adplug,
        what: c_int,
        buf: *mut c_char,
        len: c_int,
    ) -> c_int;
    pub fn chippy_adplug_probe(
        a: *mut chippy_adplug,
        subsong: c_int,
        max_ms: c_ulong,
        after_ms: c_ulong,
        loops: *mut c_int,
        notes: *mut c_int,
    ) -> c_ulong;
}
