//! Rips the instrument and drum samples a tune plays into a folder of WAV
//! files (see `chippy_core::notes::rip`), each at the rate the tune plays
//! it, or at RATE Hz:
//! `cargo run -p chippy-core --example samples -- PATH OUT_DIR [RATE] [SUBTRACK]`
use chippy_core::notes::{key_name, rip};
use chippy_core::vfs;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: samples PATH OUT_DIR [RATE] [SUBTRACK]";
    let path = args.next().expect(usage);
    let out = std::path::PathBuf::from(args.next().expect(usage));
    let rate: Option<u32> = args.next().and_then(|s| s.parse().ok()).filter(|&r| r > 0);
    let sub: Option<u32> = args.next().and_then(|s| s.parse().ok());
    let loc = match vfs::resolve(path.as_ref())? {
        vfs::Node::Tracks(l) => l,
        n => anyhow::bail!("not a file: {n:?}"),
    };
    let ripped = rip::rip(&loc, sub)?;
    std::fs::create_dir_all(&out)?;
    for r in &ripped {
        let file = out.join(format!("{}.wav", r.name));
        rip::write_wav(&file, r, rate)?;
        let root = r
            .root_key
            .map(|k| format!("root {}", key_name(k.round().clamp(0.0, 127.0) as u8)))
            .unwrap_or_default();
        println!(
            "{:<48} {:>6} samples at {:>5.0} Hz{} {:>4} uses  {root}",
            r.name,
            r.sound.pcm.len(),
            r.rate,
            if r.sound.loop_start.is_some() {
                " looped"
            } else {
                "       "
            },
            r.uses
        );
    }
    println!("{} samples written to {}", ripped.len(), out.display());
    Ok(())
}
