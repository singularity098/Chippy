//! Fetching one of the files Chippy needs from the web, checked against its
//! SHA-256: nothing is there until it is whole, and right.

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub(crate) fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .build()
        .into()
}

/// Downloads `url`, of at most `max` bytes, to `to`. `progress` hears of
/// each piece: its size, and the size of the whole (0 when unknown).
pub(crate) fn fetch(
    url: &str,
    max: u64,
    sha256: &str,
    to: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<()> {
    let part = to.with_extension("part");
    let result = (|| {
        let mut response = agent().get(url).call().context("downloading")?;
        let total = response.body().content_length().unwrap_or(0);
        let mut body = response.body_mut().with_config().limit(max + 1).reader();
        let mut out =
            std::fs::File::create(&part).with_context(|| format!("writing {}", part.display()))?;
        let mut hash = Sha256::new();
        let mut buf = vec![0u8; 128 * 1024];
        loop {
            if cancel.load(Ordering::Relaxed) {
                bail!("cancelled");
            }
            let n = body.read(&mut buf).context("the download broke off")?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            out.write_all(&buf[..n]).context("writing the download")?;
            progress(n as u64, total);
        }
        out.sync_all().context("writing the download")?;
        let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if got != sha256 {
            bail!("the download was damaged; try again");
        }
        drop(out);
        std::fs::rename(&part, to).with_context(|| format!("writing {}", to.display()))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}
