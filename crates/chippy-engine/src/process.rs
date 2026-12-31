//! Running a program with its output read as it comes, stoppable from
//! another thread.

use std::io::{BufRead, BufReader, Read};
use std::process::{ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Debug)]
pub struct Finished {
    pub ok: bool,
    /// The end of what it wrote to stderr.
    pub errors: String,
}

/// Runs `cmd`, handing each line of its stdout to `line`. Once `cancel` is
/// set it is asked to end, with whatever it started, then made to.
pub fn run(
    cmd: Command,
    cancel: &AtomicBool,
    mut line: impl FnMut(&str),
) -> std::io::Result<Finished> {
    run_with(cmd, cancel, |stdout| {
        let mut reader = BufReader::new(stdout);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => line(String::from_utf8_lossy(&buf).trim_end()),
            }
        }
    })
}

/// The same, handing over its stdout as it comes: `piece` by piece.
pub fn run_bytes(
    cmd: Command,
    cancel: &AtomicBool,
    mut piece: impl FnMut(&[u8]),
) -> std::io::Result<Finished> {
    run_with(cmd, cancel, |mut stdout| {
        let mut buf = vec![0u8; 64 * 1024];
        while let Ok(n @ 1..) = stdout.read(&mut buf) {
            piece(&buf[..n]);
        }
    })
}

/// (`read` reads all of its stdout.)
fn run_with(
    mut cmd: Command,
    cancel: &AtomicBool,
    read: impl FnOnce(ChildStdout),
) -> std::io::Result<Finished> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // A group of its own, to stop the programs it runs too.
        cmd.process_group(0);
        // Killed or crashed, Chippy leaves nothing running behind (this
        // thread, which the signal goes by, waits for the program below).
        // SAFETY: prctl is safe to call between fork and exec.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(NO_WINDOW);
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stderr = child.stderr.take().expect("piped");
    let stdout = child.stdout.take().expect("piped");
    let pid = child.id();
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        let errors = s.spawn(move || {
            let mut tail = Vec::new();
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = stderr.read(&mut buf) {
                tail.extend_from_slice(&buf[..n]);
                if tail.len() > 32_768 {
                    tail.drain(..tail.len() - 16_384);
                }
            }
            String::from_utf8_lossy(&tail).into_owned()
        });
        s.spawn(|| {
            let mut waited = 0;
            while !done.load(Ordering::Relaxed) {
                if cancel.load(Ordering::Relaxed) {
                    // (Asked first; made to after three seconds.)
                    if waited == 0 || waited == 60 {
                        stop(pid, waited > 0);
                    }
                    waited += 1;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        read(stdout);
        let status = child.wait();
        done.store(true, Ordering::Relaxed);
        Ok(Finished {
            ok: status?.success() && !cancel.load(Ordering::Relaxed),
            errors: errors.join().unwrap_or_default(),
        })
    })
}

/// (CREATE_NO_WINDOW: no console flashes up.)
#[cfg(windows)]
const NO_WINDOW: u32 = 0x0800_0000;

fn stop(pid: u32, hard: bool) {
    #[cfg(unix)]
    // SAFETY: a plain system call, on the group of a child not yet waited
    // for (so the number is still its own).
    unsafe {
        libc::kill(
            -(pid as i32),
            if hard { libc::SIGKILL } else { libc::SIGTERM },
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = hard;
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .creation_flags(NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn lines_and_errors() {
        let mut c = Command::new("sh");
        c.args(["-c", "echo one; echo two; echo 'ERROR: no' >&2; exit 3"]);
        let mut got = Vec::new();
        let f = run(c, &AtomicBool::new(false), |l| got.push(l.to_string())).unwrap();
        assert_eq!(got, ["one", "two"]);
        assert!(!f.ok);
        assert_eq!(f.errors, "ERROR: no\n");
    }

    #[test]
    fn stops_with_its_children() {
        let mut c = Command::new("sh");
        c.args(["-c", "sleep 30 & sleep 30; echo late"]);
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let k = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            k.store(true, Ordering::Relaxed);
        });
        let t = std::time::Instant::now();
        let f = run(c, &cancel, |_| {}).unwrap();
        assert!(!f.ok);
        assert!(t.elapsed() < Duration::from_secs(5));
    }
}
