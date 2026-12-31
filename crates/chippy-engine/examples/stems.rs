//! Leaves instruments out of a file, with the models downloaded for Chippy:
//! `cargo run --release --example stems -- song.mp3 demucs6 drums,bass out.wav`.
//! With `gpu` after that, on the graphics card (fetching what that takes).

use chippy_core::{decode, open_decoder, vfs, DecodeOptions, TrackRef};
use chippy_engine::stems::{self, Model, Panel, Stem};
use std::io::Write;
use std::sync::Arc;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (gpu, args) = match args.as_slice() {
        [args @ .., last] if last == "gpu" => (true, args),
        args => (false, args),
    };
    let [file, model, muted, out] = args else {
        anyhow::bail!("usage: stems FILE demucs6|demucs4|spleeter drums,bass,... OUT.wav [gpu]");
    };
    let mut panel = Panel::new(model, gpu);
    let look = |panel: &mut Panel| {
        std::thread::sleep(std::time::Duration::from_millis(250));
        panel.refresh();
        panel.view().gpu.clone()
    };
    if gpu && look(&mut panel).is_some_and(|g| !g.installed) {
        panel.pick_gpu();
        while look(&mut panel).is_some_and(|g| g.progress.is_some()) {}
    }
    let model = Model::from_id(model);
    let muted = Stem::ALL
        .into_iter()
        .filter(|s| {
            muted
                .split(',')
                .any(|m| !m.is_empty() && s.name().to_lowercase().starts_with(m))
        })
        .fold(0, |mask, s| mask | s.bit());
    let vfs::Node::Tracks(loc) = vfs::resolve(file.as_ref())? else {
        anyhow::bail!("{file} is not a track");
    };
    // (For MIDI files.)
    decode::midi::set_soundfont(Some(decode::midi::builtin_soundfont()), None);
    let dec = open_decoder(&TrackRef { loc, sub: None }, &DecodeOptions::default())?;
    let began = std::time::Instant::now();
    let mut dec = stems::filter(dec, model, muted, Arc::default())?;
    let mut sound: Vec<u8> = Vec::new();
    let rate = dec.sample_rate();
    let mut buf = vec![0f32; 8192];
    loop {
        let n = dec.read(&mut buf)?;
        if n == 0 {
            break;
        }
        for s in &buf[..n * 2] {
            sound.extend(s.to_le_bytes());
        }
    }
    let seconds = sound.len() as f64 / 8.0 / rate as f64;
    let took = began.elapsed().as_secs_f64();
    println!(
        "{}: {}; {seconds:.1} s in {took:.1} s ({:.2} times as fast as it plays)",
        model.name(),
        stems::muted_text(model, muted),
        seconds / took
    );
    if let Some(g) = look(&mut panel) {
        let on = if g.chosen { "yes" } else { "no" };
        println!("{}: {on} ({})", g.name, g.detail);
    }
    // A WAV file of 32-bit floats.
    let mut f = std::io::BufWriter::new(std::fs::File::create(out)?);
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + sound.len() as u32).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&3u16.to_le_bytes())?;
    f.write_all(&2u16.to_le_bytes())?;
    f.write_all(&rate.to_le_bytes())?;
    f.write_all(&(rate * 8).to_le_bytes())?;
    f.write_all(&8u16.to_le_bytes())?;
    f.write_all(&32u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&(sound.len() as u32).to_le_bytes())?;
    f.write_all(&sound)?;
    f.flush()?;
    Ok(())
}
