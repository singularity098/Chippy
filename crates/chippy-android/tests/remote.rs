//! Opening a file by its web address, as the Compose UI does. (A test
//! binary of its own: the engine keeps its folders in the environment.)

use chippy_android::*;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Seen {
    browser: Option<BrowserState>,
    playlist: Option<PlaylistState>,
    settings: Option<SettingsState>,
    events: Vec<UiEvent>,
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
    fn now(&self, _: NowState) {}
    fn settings(&self, s: SettingsState) {
        self.0.lock().unwrap().settings = Some(s);
    }
    fn export(&self, _: ExportState) {}
    fn tabs(&self, _: TabsState) {}
    fn art(&self, _: Option<Vec<u8>>) {}
    fn event(&self, e: UiEvent) {
        self.0.lock().unwrap().events.push(e);
    }
}

/// Three silent seconds of 8-bit mono WAV.
fn wav() -> Vec<u8> {
    let mut wav = b"RIFF".to_vec();
    wav.extend(24_036u32.to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data");
    wav.extend(24_000u32.to_le_bytes());
    wav.extend([128u8; 24_000]);
    wav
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
fn plays_a_file_by_its_web_address() {
    use std::io::{Read, Write};
    let data = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    let body = wav();
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/My%20Tone.wav", server.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut s, _) = server.accept().unwrap();
        let _ = s.read(&mut [0u8; 2048]);
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        s.write_all(head.as_bytes()).unwrap();
        s.write_all(&body).unwrap();
    });

    let seen = Arc::new(Mutex::new(Seen::default()));
    let engine = Engine::new(
        data.path().to_string_lossy().into(),
        storage.path().to_string_lossy().into(),
        Box::new(NoVault),
        Box::new(Collect(seen.clone())),
    );
    engine.pick_replaygain(2);
    wait_for(&seen, "the setting", |s| {
        s.settings.as_ref().is_some_and(|s| s.replaygain == 2)
    });
    engine.open_url(url, String::new());
    wait_for(&seen, "the downloaded track", |s| {
        // (Titled by its file's name until its tags are read.)
        s.playlist
            .as_ref()
            .is_some_and(|p| p.playing == 0 && p.rows.len() == 1 && p.rows[0].title == "My Tone")
            && s.browser.as_ref().is_some_and(|b| b.download.is_none())
    });
    {
        let s = seen.lock().unwrap();
        // The browser stays where it was.
        assert_eq!(s.browser.as_ref().unwrap().title, "Internal storage");
    }
    // Held in memory, not saved.
    assert!(!data.path().join("remote").exists());
    let start = Instant::now();
    while engine.frame().position_ms < 100 {
        assert!(start.elapsed() < Duration::from_secs(10), "it never played");
        std::thread::sleep(Duration::from_millis(20));
    }
    // What can't be opened is said, and changes nothing.
    engine.open_url("ftp://a.org/x.mp3".into(), String::new());
    wait_for(&seen, "the refusal", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, UiEvent::Toast { error: true, .. }))
    });
}
