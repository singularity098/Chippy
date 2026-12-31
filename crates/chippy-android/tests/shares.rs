//! Music on a network share, from signing in to playing it, against a real
//! server: Samba's. Without one installed there is nothing to test.

use chippy_android::*;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[path = "../../smb-shares/tests/samba/mod.rs"]
mod samba;
use samba::{Samba, PASSWORD};

#[derive(Default)]
struct Seen {
    browser: Option<BrowserState>,
    playlist: Option<PlaylistState>,
    now: Option<NowState>,
    settings: Option<SettingsState>,
    events: Vec<UiEvent>,
}

struct Collect(Arc<Mutex<Seen>>);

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

/// Turns every bit over: enough to see that it was asked.
struct Flip;
impl Vault for Flip {
    fn seal(&self, open: Vec<u8>) -> Option<Vec<u8>> {
        Some(open.iter().map(|b| !b).collect())
    }
    fn open(&self, sealed: Vec<u8>) -> Option<Vec<u8>> {
        self.seal(sealed)
    }
}

/// A 3 s, 44.1 kHz stereo sine WAV.
fn tone(path: &std::path::Path) {
    let rate = 44_100u32;
    let mut pcm = Vec::new();
    for i in 0..rate * 3 {
        let s = ((i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 12_000.0) as i16;
        pcm.extend(s.to_le_bytes());
        pcm.extend(s.to_le_bytes());
    }
    let mut f = b"RIFF".to_vec();
    f.extend((36 + pcm.len() as u32).to_le_bytes());
    f.extend(b"WAVEfmt ");
    f.extend(16u32.to_le_bytes());
    f.extend(1u16.to_le_bytes());
    f.extend(2u16.to_le_bytes());
    f.extend(rate.to_le_bytes());
    f.extend((rate * 4).to_le_bytes());
    f.extend(4u16.to_le_bytes());
    f.extend(16u16.to_le_bytes());
    f.extend(b"data");
    f.extend((pcm.len() as u32).to_le_bytes());
    f.extend(pcm);
    std::fs::write(path, f).unwrap();
}

#[test]
fn signs_in_browses_and_plays() {
    let Some(samba) = Samba::start() else {
        return;
    };
    let files = samba.dir.path().join("films");
    let tone_wav = files.join("a tone.wav");
    tone(&tone_wav);
    std::fs::copy(&tone_wav, files.join("b tone.wav")).unwrap();
    std::fs::write(files.join("List.m3u"), "B TONE.wav\na tone.wav\n").unwrap();
    std::fs::write(files.join("b tone.lrc"), "[00:00.50]One\n").unwrap();
    let mut z = zip::ZipWriter::new(std::fs::File::create(files.join("Pack.zip")).unwrap());
    let stored = zip::write::SimpleFileOptions::default();
    z.start_file("Disc 1/in zip.wav", stored).unwrap();
    std::io::Write::write_all(&mut z, &std::fs::read(&tone_wav).unwrap()).unwrap();
    z.finish().unwrap();

    let data = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let engine = Engine::new(
        data.path().to_string_lossy().into(),
        storage.path().to_string_lossy().into(),
        Box::new(Flip),
        Box::new(Collect(seen.clone())),
    );
    let wait = |what: &str, ok: &dyn Fn(&Seen) -> bool| {
        let start = Instant::now();
        while !ok(&seen.lock().unwrap()) {
            if start.elapsed() > Duration::from_secs(15) {
                let s = seen.lock().unwrap();
                panic!("no {what}: {:?} {:?} {:?}", s.now, s.browser, s.events);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let titled = |t: &'static str| {
        move |s: &Seen| {
            let b = s.browser.as_ref().unwrap();
            b.title == t && !b.waiting
        }
    };

    // Going there without a login asks for one.
    let share = samba.path("/films").to_string_lossy().into_owned();
    engine.go_path(share.clone());
    wait("question", &|s| {
        s.events
            .iter()
            .any(|e| matches!(e, UiEvent::SignIn { address, .. } if *address == share))
    });
    let user = samba.user.clone();
    let wrong = engine.open_share(share.clone(), user.clone(), "nope".into(), true);
    assert!(wrong.unwrap().contains("does not accept"));
    let right = engine.open_share(share.clone(), user.clone(), PASSWORD.into(), true);
    assert_eq!(right, None);
    wait("listing", &titled("films"));
    {
        let s = seen.lock().unwrap();
        let b = s.browser.as_ref().unwrap();
        let names: Vec<&str> = b.items.iter().map(|i| i.stem.as_str()).collect();
        assert_eq!(names, ["List", "New", "Pack", "a tone", "b tone"]);
        assert!(b.can_up && b.music_dirs[0].remote && b.music_dirs[0].current);
        let settings = s.settings.as_ref().unwrap();
        assert_eq!(settings.servers.len(), 1);
        assert_eq!(settings.servers[0].user, user);
    }
    // The password is nowhere to be read, in no file.
    engine.save();
    let mut sealed = false;
    for f in std::fs::read_dir(data.path()).unwrap().flatten() {
        if let Ok(d) = std::fs::read(f.path()) {
            let has = |p: &[u8]| d.windows(p.len()).any(|w| w == p);
            assert!(!has(PASSWORD.as_bytes()), "{:?}", f.path());
            sealed |= f.file_name() == "shares.sealed";
        }
    }
    assert!(sealed);

    // The second file, with the first in the playlist too.
    let playing = |t: &'static str| {
        move |s: &Seen| {
            s.now
                .as_ref()
                .is_some_and(|n| n.title == t && n.state == PlayState::Playing)
        }
    };
    engine.activate(4);
    wait("music", &playing("b tone"));
    let started = Instant::now();
    while engine.frame().position_ms < 300 {
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "it stands still"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(engine.lyrics().unwrap().lines[0].text, "One");
    let info = engine.track_info(1).unwrap();
    assert!(info.fields.iter().any(|f| f.label == "File size"));

    // A playlist there, whose names differ in case.
    engine.activate(0);
    wait("the playlist's tracks", &titled("List.m3u"));
    wait("its first", &playing("B TONE"));

    // Into the archive, and up again to the server and its shares.
    engine.go_path(format!("{share}/Pack.zip/Disc 1"));
    wait("the archive", &titled("Disc 1"));
    engine.activate(0);
    wait("music in it", &playing("in zip"));
    engine.go_up();
    wait("its top", &titled("Pack.zip"));
    engine.go_up();
    wait("the share", &titled("films"));
    engine.go_up();
    wait("the server", &|s| {
        let b = s.browser.as_ref().unwrap();
        !b.waiting && b.items.iter().any(|i| i.stem == "open") && !b.can_up
    });

    // A search below, a folder that isn't there, and signed out.
    engine.go_path(share.clone());
    wait("the share", &titled("films"));
    engine.set_search("zip".into());
    engine.run_search();
    wait("results", &|s| {
        let b = s.browser.as_ref().unwrap();
        b.items.iter().any(|i| i.stem == "in zip")
    });
    engine.go_path(format!("{share}/gone"));
    wait("the error", &|s| {
        let b = s.browser.as_ref().unwrap();
        b.status_error && b.status.contains("is not there")
    });
    engine.sign_out(samba.server());
    assert!(!data.path().join("shares.sealed").exists());
    engine.shutdown();
}
