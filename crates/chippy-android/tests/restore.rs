//! Starting with a last session: the browser opens where its track is. (A
//! file of its own: the engine keeps its folders in the environment, one
//! per process.)

use chippy_android::*;
use chippy_core::settings::Session;
use chippy_core::vfs::{Location, TrackRef};
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use std::time::Duration;

struct Browsed(Mutex<Sender<BrowserState>>);

struct NoVault;
impl Vault for NoVault {
    fn seal(&self, _: Vec<u8>) -> Option<Vec<u8>> {
        None
    }
    fn open(&self, _: Vec<u8>) -> Option<Vec<u8>> {
        None
    }
}

impl Listener for Browsed {
    fn browser(&self, s: BrowserState) {
        let _ = self.0.lock().unwrap().send(s);
    }
    fn playlist(&self, _: PlaylistState) {}
    fn now(&self, _: NowState) {}
    fn settings(&self, _: SettingsState) {}
    fn export(&self, _: ExportState) {}
    fn tabs(&self, _: TabsState) {}
    fn art(&self, _: Option<Vec<u8>>) {}
    fn event(&self, _: UiEvent) {}
}

#[test]
fn starts_in_the_last_tracks_folder() {
    let data = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    let music = storage.path().join("Music").join("Chip");
    std::fs::create_dir_all(&music).unwrap();
    // A silent half second of 8-bit mono WAV.
    let mut wav = b"RIFF".to_vec();
    wav.extend(4036u32.to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data");
    wav.extend(4000u32.to_le_bytes());
    wav.extend([128u8; 4000]);
    std::fs::write(music.join("a.wav"), &wav).unwrap();
    std::fs::write(music.join("b.wav"), &wav).unwrap();

    std::env::set_var("CHIPPY_HOME", data.path());
    let session = Session {
        tracks: vec![TrackRef::file(Location::Fs(music.join("b.wav")))],
        current: Some(0),
        position_ms: 0,
    };
    session.save().unwrap();

    let (tx, rx) = std::sync::mpsc::channel();
    let _engine = Engine::new(
        data.path().to_string_lossy().into(),
        storage.path().to_string_lossy().into(),
        Box::new(NoVault),
        Box::new(Browsed(Mutex::new(tx))),
    );
    let b = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(b.title, "Chip");
    assert_eq!(b.items.len(), 2);
    assert_eq!(b.selected, 1);
}
