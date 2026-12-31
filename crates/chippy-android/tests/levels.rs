//! How long the instruments' mutes and faders last, as the Compose UI has
//! them. (A test binary of its own: the engine keeps its folders in the
//! environment, and what plays is the whole process's.)

use chippy_android::*;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Seen {
    browser: Option<BrowserState>,
    playlist: Option<PlaylistState>,
    now: Option<NowState>,
}

struct Collect(Arc<Mutex<Seen>>);

struct NoVault;
impl Vault for NoVault {
    fn seal(&self, _: Vec<u8>) -> Option<Vec<u8>> {
        None
    }
    fn open(&self, _: Vec<u8>) -> Option<Vec<u8>> {
        None
    }
}

impl Listener for Collect {
    fn browser(&self, s: BrowserState) {
        self.0.lock().unwrap().browser = Some(s);
    }
    fn playlist(&self, s: PlaylistState) {
        self.0.lock().unwrap().playlist = Some(s);
    }
    fn now(&self, s: NowState) {
        self.0.lock().unwrap().now = Some(s);
    }
    fn settings(&self, _: SettingsState) {}
    fn export(&self, _: ExportState) {}
    fn tabs(&self, _: TabsState) {}
    fn art(&self, _: Option<Vec<u8>>) {}
    fn event(&self, _: UiEvent) {}
}

/// Three silent seconds of 8-bit mono WAV.
fn wav(path: &Path) {
    let mut wav = b"RIFF".to_vec();
    wav.extend(24_036u32.to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data");
    wav.extend(24_000u32.to_le_bytes());
    wav.extend([128u8; 24_000]);
    std::fs::write(path, wav).unwrap();
}

fn wait_for(seen: &Arc<Mutex<Seen>>, what: &str, ok: impl Fn(&Seen) -> bool) {
    let start = Instant::now();
    while !ok(&seen.lock().unwrap()) {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn levels_last_as_long_as_the_playlist() {
    let data = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    let (one, two) = (storage.path().join("One"), storage.path().join("Two"));
    for (dir, names) in [(&one, ["a.wav", "b.wav"]), (&two, ["c.wav", "d.wav"])] {
        std::fs::create_dir_all(dir).unwrap();
        names.iter().for_each(|n| wav(&dir.join(n)));
    }
    let seen = Arc::new(Mutex::new(Seen::default()));
    let engine = Engine::new(
        data.path().to_string_lossy().into(),
        storage.path().to_string_lossy().into(),
        Box::new(NoVault),
        Box::new(Collect(seen.clone())),
    );
    // Files as big as Spleeter's, with nothing in them: it counts as
    // downloaded (and the sound, being silent, never needs it).
    let models = chippy_core::settings::config_dir().join("separation");
    std::fs::create_dir_all(&models).unwrap();
    for (name, size) in [
        ("vocals", 19_681_064),
        ("drums", 19_681_063),
        ("bass", 19_681_062),
        ("other", 19_681_063),
    ] {
        let f = std::fs::File::create(models.join(format!("spleeter_{name}.onnx"))).unwrap();
        f.set_len(size).unwrap();
    }
    for library in ["libonnxruntime-1.32.0.so", "onnxruntime-1.32.0.dll"] {
        std::fs::write(models.join(library), "").unwrap();
    }
    wait_for(&seen, "the model", |s| {
        s.now.as_ref().is_some_and(|n| n.stems.ready)
    });

    let open = |dir: &Path, i: u32, title: &str| {
        engine.go_path(dir.to_string_lossy().into());
        engine.activate(i);
        wait_for(&seen, title, |s| {
            s.now.as_ref().is_some_and(|n| n.title == title)
        });
    };
    let changed = |yes: bool, when: &str| {
        wait_for(&seen, when, |s| {
            s.now.as_ref().is_some_and(|n| n.stems.any_muted == yes)
        });
    };
    let set = || {
        engine.toggle_stem(0);
        engine.set_stem_fader(1, 1.0);
        changed(true, "the change");
        let s = seen.lock().unwrap();
        let stems = &s.now.as_ref().unwrap().stems;
        assert!(!stems.rows[0].playing && stems.rows[1].level == "+12 dB");
        assert_eq!(stems.text, "No drums, levels changed");
    };

    open(&one, 0, "a");
    set();
    // The next of the playlist, by a button or in the browser.
    engine.next();
    wait_for(&seen, "the next", |s| s.now.as_ref().unwrap().title == "b");
    std::thread::sleep(Duration::from_millis(300));
    changed(true, "it to last");
    open(&one, 0, "a");
    std::thread::sleep(Duration::from_millis(300));
    changed(true, "it to last");
    // A file from elsewhere.
    open(&two, 0, "c");
    changed(false, "another playlist");
    // Another put after it is of the same playlist.
    set();
    engine.go_path(one.to_string_lossy().into());
    engine.add_to_playlist(1);
    wait_for(&seen, "it to be added", |s| {
        s.playlist.as_ref().is_some_and(|p| p.rows.len() == 3)
    });
    engine.play_row(2);
    wait_for(&seen, "what was added", |s| {
        s.now.as_ref().unwrap().title == "b"
    });
    std::thread::sleep(Duration::from_millis(300));
    changed(true, "it to last");
    engine.clear_playlist();
    changed(false, "an empty playlist");
    // A fader alone, and back.
    engine.set_stem_fader(2, 0.0);
    changed(true, "a fader");
    engine.reset_stem_fader(2);
    changed(false, "a fader put back");
}
