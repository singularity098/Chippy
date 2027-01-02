//! Chippy's playback engine, free of any UI toolkit: the sound output, the
//! player thread that decodes ahead of it, the spectrum, album art,
//! exporting, and the guitar tab view. The desktop app (`crates/chippy`, Slint) and the Android
//! library (`crates/chippy-android`, Jetpack Compose through UniFFI) both
//! drive it.

pub mod art;
pub mod audio;
mod download;
pub mod eq;
pub mod export;
pub mod instrument;
pub mod midimode;
pub mod mutes;
pub mod pads;
pub mod player;
mod process;
pub mod remote;
pub mod sf2;
pub mod spectrum;
pub mod stems;
pub mod tabs;
pub mod xpn;
pub mod ytdlp;

/// Lowers the calling thread's priority, for work in the background
/// (reading tags, which can mean running a whole track through its
/// emulator; album art; searching; exporting): the player thread and the
/// window come first, so a busy moment does not starve the sound.
pub fn background_thread() {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: plain system calls on this thread; nice values are per thread
    // on Linux.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 10);
    }
    #[cfg(windows)]
    windows_priority(-2); // THREAD_PRIORITY_LOWEST
}

/// Sets the calling thread's priority. (Windows' threads don't take after
/// the one that starts them: each has to set its own.)
#[cfg(windows)]
fn windows_priority(priority: i32) {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThread() -> *mut std::ffi::c_void;
        fn SetThreadPriority(thread: *mut std::ffi::c_void, priority: i32) -> i32;
    }
    // SAFETY: plain system calls on this thread.
    unsafe {
        SetThreadPriority(GetCurrentThread(), priority);
    }
}

/// Has the calling thread run only where nothing else wants to (and those it
/// starts, except on Windows): for long, heavy work while music plays, perhaps beside other
/// music software. (There is no way back from it.)
pub(crate) fn idle_thread() {
    background_thread();
    #[cfg(target_os = "linux")]
    // SAFETY: a plain system call on this thread, with a parameter that
    // outlives it.
    unsafe {
        let param: libc::sched_param = std::mem::zeroed();
        libc::sched_setscheduler(0, libc::SCHED_IDLE, &param);
    }
    #[cfg(target_os = "android")]
    // SAFETY: as in `background_thread`.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 19);
    }
    #[cfg(windows)]
    windows_priority(-15); // THREAD_PRIORITY_IDLE
}
