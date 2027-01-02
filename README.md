# Chippy

A music player for chiptunes (and everything else), in Rust with a
[Slint](https://slint.dev) interface on the desktop and a native
[Jetpack Compose](https://developer.android.com/compose) one on Android.
There is no library to build: a file
browser slides in from the left edge and you play music straight from your
folders, from inside zip/7z archives, and from inside multi-track chiptune
files as if they were folders.

![Chippy playing an album](docs/screenshot.png)

| File browser (inside an NSF) | Settings |
| --- | --- |
| ![The file browser listing the tracks of an NSF](docs/browser.png) | ![The settings panel](docs/settings.png) |

## What it plays

| Engine | Formats |
| --- | --- |
| [Game Music Emu](https://github.com/libgme/game-music-emu) | NSF, NSFE, SPC, VGM, VGZ, GBS, HES, KSS, AY, SAP, GYM (M3U track lists next to NSF/GBS/etc. are read for track names and lengths) |
| [lazyusf2](https://github.com/derselbst/lazyusf2) | USF and miniUSF (Nintendo 64), with `_lib` chains |
| [vgmstream](https://github.com/vgmstream/vgmstream) | Hundreds of game formats: ADX, HCA, BRSTM, BCSTM, XWB, FSB, AT3, DSP, GENH/TXTH... including multi-subsong files, with MP3, Vorbis, Opus, ATRAC3, XMA and WMA streams inside them (through mpg123, libvorbis and FFmpeg) |
| [Audio Overload SDK](https://github.com/DeaDBeeF-Player/deadbeef/tree/master/plugins/psf) | PSF/miniPSF (PlayStation), PSF2/miniPSF2 (PlayStation 2), SSF/miniSSF (Saturn), DSF/miniDSF (Dreamcast), QSF/miniQSF (Capcom QSound), SPU. No console BIOS needed |
| [mGBA](https://mgba.io) (GBA core) | GSF and miniGSF (Game Boy Advance); and GBA ROMs (`.gba`): the songs of games using Nintendo's m4a (Sappy) sound engine, as most do, played by the game's own engine |
| vio2sf (DeSmuME) | 2SF and mini2SF (Nintendo DS) |
| Chippy's own DS sound player (after [SSEQ Player](https://github.com/CyberBotX/in_xsf) and FeOS Sound System) | DS sound archives (SDAT) and DS ROMs (`.nds`): their sequences, named as the game names them |
| [Mednafen](https://mednafen.github.io)'s WonderSwan core | WSR (Bandai WonderSwan); NEZplug-style M3Us beside it list its songs: one for them all, or one per song (shown in the browser as the songs themselves, also inside archives) |
| [libsidplayfp](https://github.com/libsidplayfp/libsidplayfp) with reSIDfp | SID (PSID/RSID, Commodore 64), all subtunes; HVSC's `Songlengths.md5` gives lengths when found above the tune |
| Chippy's own Z80 + SN76489 | SGC (Sega Master System / Game Gear, not the FM unit; ColecoVision with its BIOS, see [ROM files](#rom-files)) |
| [ymfm](https://github.com/aaronsgiles/ymfm) (Yamaha's FM chips) | S98 (PC-98, PC-88, X1, MSX... register logs, versions 1 to 3: YM2608 OPNA, YM2203 OPN, YM2612, YM2151, YM2413, OPL/OPL2/OPL3, SSG/AY, SN76489), with their Shift-JIS or UTF-8 tags and loops; and VGMs of the chips Game Music Emu lacks (YM2203, YM2608, YM2610/B, AY-3-8910: PC-88/98, Neo Geo, MSX, arcade boards), with their ADPCM data |
| [libxmp](https://github.com/libxmp/libxmp) | Tracker modules: MOD, XM, S3M, IT, MED, MTM, 669, OKT, STM, FAR, ULT, PTM, DBM, AMF, MDL, PSM, GDM, IMF, UMX... |
| [RustySynth](https://github.com/sinshu/rustysynth) | MIDI (MID, MIDI, KAR, RMI, SMF) through SF2 SoundFonts; and the DOS and Windows formats that are MIDI underneath, turned into MIDI by Chippy: DMX MUS (Doom, Heretic, Hexen, Raptor...), Miles XMIDI (XMI, every song in the file), HMI's HMP and HMI (Descent...), Windows MIDS streams |
| [AdPlug](https://github.com/adplug/adplug) with [Nuked OPL3](https://github.com/nukeykt/Nuked-OPL3) | AdLib and Sound Blaster FM music (OPL2/OPL3): DOSBox captures (DRO), id Software's IMF and WLF, RAD, HSC, A2M, D00, AMD, SA2, DTM, CFF and the other AdLib trackers, Creative's CMF, AdLib Visual Composer (ROL, MUS, IMS, with their banks), Sierra (SCI), LucasArts (LAA), Westwood (ADL), Raw captures (RAW), KSM, LDS, BAM, XSM, GOT, HERAD, VGMs of the AdLib's chips, S3Ms of AdLib instruments... Songs that loop play *Loops* times and fade; files of several songs (Westwood's) list them, leaving out the empty ones |
| The `tablature` crate ([Tabby](https://github.com/singularity098/Tabby)'s), then RustySynth | Tab files: Guitar Pro 1 and 2 (GTP), Guitar Pro 3, 4 and 5 (GP3, GP4, GP5), Guitar Pro 6 (GPX), Guitar Pro 7 and 8 (GP), MusicXML (MUSICXML, MXL), Power Tab (PTB), TablEdit (TEF), every track through the SoundFont with its repeats, tempo changes and effects (bends, slides, hammer-ons, palm muting...); songs Tabby imported from game music play the original kept in them, through the emulators above (see [MIDI mode](#using-it)) |
| Chippy's own disc readers | Game disc images opened as folders, their music files played from them (most disc games stream their music as ADX, XA, VAG, DSP, BRSTM, XWB...): ISO 9660 images (PlayStation 1, 2 and PSP, Saturn, Sega CD, Dreamcast...), the PSP's CSO, GameCube and Wii ISO, GCM, GCZ, CISO and Dolphin's RVZ and WIA, Xbox and Xbox 360 XISO; the data tracks of CD images; DS cartridges' files |
| Chippy's own reader, [chd-rs](https://github.com/SnowflakePowered/chd-rs) for CHD | CD images' audio tracks: BIN/CUE (one BIN or one per track), MAME's CHD (LZMA, Deflate, FLAC and Zstandard), Dreamcast GDI, CloneCD CCD/IMG; and CUE sheets over an album ripped to one WAV, FLAC, MP3... |
| [Symphonia](https://github.com/pdeljanov/Symphonia) | MP3, FLAC, WAV, OGG Vorbis, M4A/AAC, ALAC, AIFF, CAF, MKV/WebM audio (Opus in them through libopus) |
| vgmstream's FFmpeg (or FFmpeg directly, for files vgmstream won't take, such as those under 4 KB) | Opus, WMA (and ASF), AC-3, DTS, Monkey's Audio (APE), WavPack (WV), TTA, TAK, Musepack (MPC), Shorten (SHN), RealAudio (RA, RM), Sun/NeXT AU, Wave64, DSDIFF, Creative Voice (VOC), AMR (AMR-NB and AMR-WB voice recordings) |
| [libspeex](https://github.com/xiph/speex) | Speex (SPX): speech in Ogg, narrowband to ultra-wideband, mono or stereo, with its tags |

### ROM files

Everything plays without ROM files, but a few chips and machines play
better, or at all, with the real ones, which Chippy can't ship. Put them
beside the music that needs them, in any folder above it (your music
folder, say), in the `roms` folder of Chippy's settings folder (desktop
only), or, on Android, in a ROM folder chosen in Settings. Letter case
doesn't matter; the size must match.

Settings lists each ROM with whether it was found in those places (the
music folders and the folders above them, the `roms` folder, the chosen
ROM folder) and whether its checksum matches a known good dump. A file of
the right size with another checksum is still used, but flagged, since it
may not play right. ROMs kept deeper among the music still work for the
music beside them, but aren't checked there.

| File | Size | For |
| --- | --- | --- |
| `ym2608_adpcm_rom.bin` (or `2608_rom.bin`, `ym2608.rom`) | 8 KB | The YM2608's rhythm drums in PC-98 / PC-88 S98 and VGM files; without it they're silent |
| `coleco.rom` (or `colecovision.rom`) | 8 KB | ColecoVision SGC files, which don't open without it |
| `kernal`, `basic`, `chargen` (or VICE's `kernal-901227-03.bin`...) | 8, 8, 4 KB | Commodore 64 SID tunes the built-in stand-ins can't play (BASIC tunes, odd KERNAL calls) |

All the PSF-family formats follow `_lib` chains to their libraries, beside
the file or inside the same archive.

Tags come from [lofty](https://github.com/Serial-ATA/lofty-rs) for common
formats, and from each emulator's own metadata for chiptunes (GME track
info, PSF tags, vgmstream stream names).

## Using it

* **Opening on hover** (desktop). Resting the mouse on the left or right edge
  brings that side's panel in; *Open on hover* in Settings turns that on or
  off for each side. Open panels reach over the controls at the bottom. The
  Android app has no hover, so no such setting: swipe or use the buttons
  there.
* **File browser (left edge).** Rest the mouse on the left edge, swipe in,
  tap the edge, press `B`, or click the side panel button at the top left. While the browser is
  open, that button's arrow points back and closes it; the gear closes Settings the same way. Drag its right edge to
  make it wider or narrower; it keeps that width. When the last session is
  brought back at start, the browser opens in the folder of the track that
  was playing, with it selected; otherwise in your music folder. It has back, forward, up,
  refresh and home (your music folder), a path bar whose levels you click to
  jump to (the home folder shows as `~`; click beside them, or the pencil,
  to type a path, with suggestions of the folders and archives to finish it:
  Tab takes one, the arrows pick another; a network share you haven't been to
  is not read for them),
  and one box that searches or filters, with a button for each side by
  side at its left: Search, then Filter. A click on either is in that
  mode at once, and a click in the empty box searches. Search (`Ctrl+F`) looks through the whole music folder you are in, not
  only below the folder shown (outside your music folders, only below it),
  listing what it finds with the folder each is in. It does not look inside
  archives, which can be slow to read, unless you are inside one: then it
  searches that archive (a track
  found plays with its folder). A search's words may come in any order, in
  the name or in the folders it is in, at least one of them in the name:
  "puppets metallica" finds `Metallica/Master of Puppets/02 - Master of
  Puppets.mp3`. Filter shows only the entries containing what
  you type, and narrows search results too.
  Extensions are
  drawn dimmer than names. By default only folders, archives and music are
  listed; the eye button shows every file. A file saved without an
  extension is judged by its first bytes, so an MP3, FLAC, NSF, PSF, MIDI...
  that lost its extension is still listed and played as what it is.
* **Click a track** (tap it, on a touch screen; double-click it, with
  *Open with a single click* off in Settings) and the whole folder's music becomes the
  playlist, in order, starting from that track (or, with *Files played
  from the browser bring their folder* off in Settings, the track plays on
  its own). Playlists, files holding several tracks (multi-song
  chiptunes) or none, and CD images and game ROMs (CHD, CUE, GDI, CCD,
  GBA, NDS, SDAT: left out unopened, since they can be huge) are left out of
  the folder: they're queued only when opened themselves. Right-click for
  *Add to playlist*; adding a folder leaves out the same files. Pick
  several files and folders with `Ctrl`+click, `Shift`+click, `Shift` and
  the arrow keys or `Ctrl+A` (`Ctrl` and the arrows move without picking,
  `Ctrl+Space` picks), then add them all at once, or play them (`Enter`)
  as the playlist. *Export…* (also in the right-click menu) exports
  without touching the playlist: a folder's or archive's music, its
  folders' below it too (up to 2000 tracks), a game's songs (a ROM, an
  SDAT, an NSF), a music file, or every row picked, to anything the
  export dialog makes, a game's SoundFont among them.
* **Files too big to be music** are not opened: a file far bigger than
  any of its format (a 40 GB genome alignment called `.bam` is not Bob's
  AdLib Music) is listed as not music, and refused if opened another way,
  rather than read into memory.
  Files opened from outside Chippy have a setting of their own for
  bringing their folder.
* **Archives** (`.zip`, `.7z`, `.tar`, `.tar.gz`/`.tgz`, `.rar`, and `.rsn` SNES
  music packs) open like folders.
* **Multi-track files** (NSF, NSFE, GBS, HES, KSS, AY, SAP, SID, SGC, WSR
  with an M3U, and vgmstream files with subsongs) open like folders listing their tracks by number and
  title. A file with one track just plays.
* **Game ROMs.** A GBA ROM opens like an NSF, listing its songs by their
  number in the game's song table (songs listed twice, and empty ones, are
  left out). Chippy finds Nintendo's m4a engine in it the way saptapper
  does, and a small driver of its own starts each song and runs the engine
  every frame, so mGBA plays it as the game would; games with other sound
  engines aren't opened. A DS ROM (or an SDAT) lists its sequences with
  the names the game gives them, played by a DS sound player of Chippy's
  own. Songs don't say how long they are, so their sequences are walked:
  one that loops plays its loop as many times as *Loops* in Settings says
  (twice at first) and fades, one that ends stops there. Their notes are
  read for MIDI export and guitar tab too.
* **Disc images** (ISO, CSO, GCM, GCZ, CISO, RVZ, WIA, XISO) open like folders of
  the disc's files, and the music among them plays, read from the image as
  it plays (not unpacked). A CD image's data track, a DVD CHD (PlayStation
  2) and a DS cartridge list their files in a **Files** folder after their
  tracks. PlayStation XA audio is read as the raw sectors it needs, so it
  plays from BIN/CUE and CHD images (an ISO keeps only the sectors' data,
  which isn't enough for XA). A Wii disc's files are those of its game
  partition, decrypted as they are read (RVZ and WIA keep them decrypted
  already). 3DS and Switch games are encrypted and aren't opened.
* **CD images** (a game's CUE, CHD, GDI or CCD) open like folders listing
  their audio tracks, numbered as on the disc (the data track's files are
  in the Files folder after them), with the CUE's titles where it has them. The BINs, IMG and track
  files a sheet names aren't listed beside it unless every file is shown.
  A track stops where the next one's pregap starts (on game discs, two
  seconds of silence). Images inside archives are unpacked into memory to
  play.
* **Playlists** (M3U, M3U8, PLS, XSPF and Windows Media Player's WPL)
  open like folders listing their
  tracks in the playlist's order, by the titles it gives them; opening one
  (from the browser, or from outside Chippy) plays it all from the top, and
  *Add to playlist* adds its tracks. Entries may be relative or absolute
  paths, or `file://` URLs, and may run into archives and multi-track files;
  letter case is forgiven where the disk disagrees (playlists made on
  Windows). Internet streams are skipped, as are entries that can't be found.
  The M3Us beside chiptunes that only name their songs (`game.m3u` next to
  `game.nsf`) aren't listed as playlists.
* **Paths run through all of this**: you can type
  `~/music/nes.zip/Mega Man 2.nsfe` in the path box, or pass it on the
  command line.
* **Playlist.** Track, title, artist, album and length are shown; right-click
  the header for more columns (genre, year, system, format, sample rate,
  bitrate, channels, copyright, ripper, comment, file name, path). The
  columns are as wide as their text needs, and when there isn't room for all
  of it only the widest are cut; drag a header's edge to set the widths
  yourself, and *Automatic widths* in the header's menu goes back. Double-click to play (tap, on a touch screen),
  `Delete` to remove. Several tracks are picked as in the file browser
  (`Ctrl`+click, `Shift`+click, `Shift` and the arrows, `Ctrl+A`), to
  remove them together.
  Right-click a track for *Properties…* (every tag and detail, with *Copy
  all*) and *Export…* (the tracks picked, when it is one of them).
* **Export** the playlist (or one track) to WAV, FLAC, MP3 or Opus: the
  button above the playlist. One tagged file per track; looping chiptunes
  end as they play, at their length with the fade. An export into the
  music's own folder never writes over the music: the new file gets a
  number (`01 Intro (2).flac`). Several tracks are
  exported at once (one per processor core, but one). FLAC is written by
  libFLAC, the reference encoder, with the audio's MD5 and a seek table;
  MP3 by LAME (with its header, for exact lengths and gapless play). Or to
  **Guitar Pro 5**: the pitched parts as tab in bars (as the guitar tab
  shows them; the track open in it, with its changes). Or to **MIDI**: the
  notes, worked out from what a tune does to its sound chips (NES, with its
  cartridge chips: VRC6, VRC7, FDS, MMC5, N163, 5B; SNES; Genesis and the
  other chips VGM logs, OPN, OPL and OPM FM among them; Game Boy, Game Boy
  Advance, PC Engine, MSX with its SCC and FM, ZX Spectrum and Amstrad CPC,
  Master System, Atari, Commodore 64, WonderSwan, PlayStation 1 and 2,
  Nintendo DS) or read from a tracker module's patterns, a MIDI track per
  channel, in the track's bars (its tempo and time signature, so the notes
  fall on the beats in a sequencer). Most GBA music is mixed by Nintendo's
  m4a (Sappy) engine, whose notes are read from the engine itself.
  Sampled instruments (SNES, PlayStation, DS, GBA, modules) are measured
  and named to pick each one's General MIDI instrument, and unpitched
  samples become drums. When no sample is taken for a kick drum, a short
  one-shot "bass" sample played over and over on one low note is taken for
  the kick it really is (as in many SNES tunes). MIDI is greyed out for tracks whose notes can't be
  found: recorded audio (MP3, FLAC, vgmstream's formats, CD audio) and the N64,
  Saturn, Dreamcast and QSound.
* **Export samples**: the instrument and drum samples a track plays,
  ripped from the sound chip's memory as the tune plays them (only the
  ones it uses, each once), into a folder of 16-bit WAV files per track:
  SNES (SPC, BRR decoded as the S-DSP does, to the bit), NES (its drums:
  see below), PlayStation 1 and 2 (PSF,
  PSF2, SPU), Nintendo DS (2SF, SDAT and DS ROMs), Game Boy Advance (GSF
  and m4a ROMs), tracker modules, and the sample chips of VGM and GYM
  files: the Genesis's YM2612 DAC (from the file's PCM bank, its DAC
  streams, or bytes written one by one, as GYMs have them), the Neo Geo's
  YM2610 (ADPCM-A drums and ADPCM-B), the PC-98's YM2608 ADPCM (also
  when the tune writes it into the chip's RAM), Sega's SegaPCM (Out Run,
  After Burner...), OKI's MSM6295 (arcade boards), Ricoh's RF5C68 and
  RF5C164 (FM Towns, Sega CD) and the NES APU's DPCM. The Genesis DAC's
  drums also show as a part of the tab view (muted with the DAC). Each file is numbered and named for what it sounds like (`03
  Drum - Acoustic Snare.wav`, `05 Instrument - Strings (A4).wav`), with a
  `smpl` chunk giving its loop and root note (a drum's General MIDI key),
  so samplers map it at once. Saved at its native rate (the rate the tune
  plays it at most, so it sounds as it does in the tune) or resampled to
  22.05, 32, 44.1, 48 or 96 kHz. The samples are dry: no envelope, filter
  or echo, and the chips' own noise channels aren't samples (but the
  NES's are ripped). From the
  command line: `cargo run -p chippy-core --example samples -- TUNE.spc
  OUT_DIR [RATE]`.
* **NES drums** as samples: most NES drums are no samples but the sound
  chip at work, so Chippy makes samples of them, one for each different
  drum the track plays: the noise channel's hi-hats and snares (with the
  volume and pitch the tune gives them, at 44.1 kHz; a hit cut short by the
  next or played softer is the same drum); the DPCM samples (as the DMC
  fetched them, bank switching and all; one played at several pitches, as
  toms often are, is a sample for each); a DPCM drum together with the
  noise that only plays along with it, as a snare is often made (`Snare +
  noise`, beside the two apart); and the PCM some games' programs play by
  writing to the DAC themselves (*Battletoads*, whose drums have fresh
  random noise in every hit: one of each is taken). They go wherever
  samples do: WAV, SoundFonts and the MPC's pads. The
  tune's bass and drums on the triangle channel stay notes.
* **SoundFont** (*SF2* beside WAV under Samples): every
  instrument and drum the tracks play in one SoundFont (`.sf2`), for any
  SoundFont player, sampler or sequencer. A sample heard in many tracks
  is kept once: samples are told apart by their sound (and loop), so a
  soundtrack's thirty tracks sharing a piano, a bass and a kit give a
  piano, a bass and a kit. Each is kept at the rate the tunes play it,
  with its loop and (on the SNES) its envelope; the same sample played
  with another envelope or tuning is one more instrument over it. Each
  pitched instrument is a preset on the General MIDI program it sounds
  like, the most played on bank 0, the next on bank 1 and so on (as GS
  "variations" are), so General MIDI files play on it as near as they
  can; the drums are a kit on bank 128, each on its General MIDI key, or
  the nearest free one when another drum has it (the hi-hats choke each
  other). *Drums* makes one kit for every track, or one per track, named
  for it. Tracks from several games (by their game tags) make a
  SoundFont each, unless *Combine* puts them in one; a new one's *File
  name* can be typed (left blank, the game's). *MIDI files too* (on at
  first) saves each track as MIDI beside the SoundFont, picking the
  SoundFont's own instruments (bank and program) and drum keys, so the
  two play the tune together: in Chippy, choose the folder in Settings
  as the SoundFont folder and the SoundFont. *Add to…* adds to a
  SoundFont made before: what it holds already is reused and only new
  samples and instruments are added, so one SoundFont grows track by
  track. The parts a chip plays itself (FM, square waves, noise) have no
  samples, and keep their General MIDI programs. When the export is done
  it says what it made ("30 tracks · 412 samples heard · 96 new · 58
  instruments · 40 drums").
* **MPC expansion** (*MPC*, last under Samples): the samples as an MPC
  expansion (`.xpn`) that plays on an MPC or in Kaia, a drum program per
  track. It opens the track's samples on banks of 4×4 pads, as on a drum machine, pad 1 at the
  bottom left, drawn as Kaia draws its pads (the pad's number, its key,
  the sample's name and note, a flash when it plays). The drums start where an MPC has them: kicks on the two
  left pads of the bottom two rows, snares on the next two, closed hi-hats
  next, open hi-hats on the right (the most used of each on the bottom
  row, the next above it), the other drums on the pads above them; the
  instruments (the samples that aren't drums) go on the top rows, top row
  first, or on a bank of their own after the drums' when bank A has no
  room for them. Click a pad, or press its key (the 4×4 block
  `1`–`4`, `Q`–`R`, `A`–`F`, `Z`–`V`, laid out as the pads are, several at
  once), to play it at once over whatever is playing: a sample plays through,
  a looped one sounds while held. Drag a pad onto another to swap them, or
  onto a bank's button and then a pad to move it to another bank (there is
  always an empty one after the last in use, up to the MPC's H).
  Right-click a pad to *Rename* its sample (the MPC shows exactly that
  name; blank puts its own back), to *Open a file* on it (a WAV, stereo and
  its loop kept, or anything else Chippy plays, up to 5 minutes) or to
  *Delete* it. *Select* switches to choosing which pads are exported (a
  tap then ticks or unticks a pad; *All*, *None*), so a pad isn't unticked
  by drumming on it. With several tracks, *Track* picks whose pads show;
  those not looked at are saved as they would start out. The pads are kept
  while Chippy runs. On Android, tap pads (several fingers play several),
  hold a pad, then drag it, to move it, and use its ⋮ button (or tap an
  empty pad) for the menu.
  *Merge into…* adds the tracks as new programs to an expansion made before,
  so one expansion can grow game by game. A new expansion's *File name*
  (its name on the MPC too) and each *Program name* can be typed (left
  blank, the game's name is used for the file and "Game - Track", such as
  "Secret of Mana - Mystic Invasion", for each program). Samples not
  renamed are called what they are, then their program (`Kick (Secret of
  Mana - Mystic Invasion).wav`, `Kick 2 (…)`), so they can be told apart
  on the MPC's screen. They are saved at 44.1 kHz with their loops, the
  hi-hats choke each other, and the cover is Chippy's artwork.
* **Lyrics** (`L`, or the button of a sheet with a note by the volume): from an
  `.lrc` file beside the track (timed: the line being sung is marked and
  kept in view, a faint `[1:23]` beside each line says when it is sung,
  and a click jumps to a line), the file's tags, a karaoke MIDI file, or a
  `.txt` file beside it.
* **Tab files** play like MIDI files, and the guitar tab (below) shows them
  as written: each track's tuning and capo (*As written (D A D G B E,
  capo 2)* among the tunings), every note on the string and fret the file
  gives, in the file's own bars. Another tuning, *Octave* or *Neck* works
  out a fingering of Chippy's own, as for any other track.
* **Guitar tab** (`T`, or the button of a sheet with a guitar): the playing track's notes laid
  out for guitar (standard, drop D, half step down), 7-string guitar (B
  standard, drop A), bass or ukulele, a part (channel) at a time, starting
  with the lead; the notes are spaced to fit the window without touching,
  with a playhead that follows the song; *Copy* gives the tab as text.
  The fingering keeps the hand in one place on the neck where it can,
  plays a passage that comes back the way it was played the first time,
  and uses open strings near the nut but not once the hand is further up
  (nor skips a string for a note close by). Click (on Android, tap) a
  note to play from it, or anywhere else in a bar to play from the bar's
  start.
  *Custom…* at the end of the tunings makes a tuning of your own from the
  one in use: start it again from any of the others, take every string a
  half step down or up, add or take off a string at either end, or tune
  each string on its own; the notes are fingered again on the new strings.
  The menu beside *Copy* (on Android, the clef button) shows the tab, **standard notation** (the staff:
  guitar on the treble clef and bass on the bass clef, written an octave
  up as usual, each note under its fret number, with its accidentals, its
  value from the beat, and its stem and flags; no beams or rests), or both.
  Another part or instrument keeps the same bars in view. Notes played
  softer than those around them (an echo of a note just played, the way
  chip tunes fake a delay) are shown in brackets, dimmer: `(5)`. *Merge…*
  reads two parts as one, added to the list of parts ("Pulse 1 + Pulse 2"):
  for a tune split across channels, to pan it or let its notes ring on,
  like the arpeggios of Zelda's dungeon theme; merge it again to add a
  third, or take it apart.
  The list of parts shows what each is played on, with an icon (a
  microphone for vocals, a Stratocaster, acoustic guitar or bass, a drum
  kit, a square, saw, triangle or sine wave
  for a chip's channels, a grand piano, a violin, a trumpet...), and lists
  the drums too. **M** mutes a part and **S** solos it (with any others
  soloed): heard for MIDI files, tab files and chiptunes in MIDI mode, and
  in the chip's own sound for NSF, SPC, GBS, VGM/VGZ, GYM, HES, AY, KSS,
  SAP, modules and SID, by silencing the chip's voices (a voice goes quiet
  once every part played on it is muted; drums spread over several voices
  can't be muted on their own and are dimmed, except an SPC's, which are
  silenced by their samples, so the drums mute and solo apart from the
  instruments on the same voices; a change is heard after
  about a second, as the sound already made plays out), for each track
  until Chippy closes. The fretboard button shows a guitar's neck under the
  controls (hidden at first): the notes of the bar playing, each named
  (`Bb`), the ones sounding lit in the theme's colours and the rest of the
  bar's greyed out.
  *Octave* shows the part an octave higher or lower; *Neck* nudges its
  shapes up or down the neck, a step at a time: the lowest-fretted notes of
  each passage move to a lower string, played higher up (or the highest to
  a higher string), to find a more comfortable way to play a riff.
  **Bars**: the tab has bar lines and bar numbers. MIDI files say where
  the bars fall, and tracker modules nearly do (four rows to a beat, a bar
  starting with each pattern); for other chiptunes, which hold only their
  sound driver's code, the beat and the bars are worked out from the notes
  (the step the notes move in, the beat they lean on, where the bass and
  the kick drum put their weight, and how the music repeats). That can be
  wrong, so the *Bars* row puts it right: the time signature, the beat
  twice or half as fast, and the bar lines a beat earlier or later.
  Ctrl-click a bar (Shift-click for a run of them; on Android double-tap,
  and hold for a run) and *Neck* moves just those bars' shapes, leaving the
  rest as they are. All of this (and a tuning of your own) is remembered
  for each track and part until Chippy closes, never saved. *Save…* writes every
  part as tab in bars, for **Guitar Pro 5** (`.gp5`; TuxGuitar and others
  open it too), as shown, with times rounded to sixteenths (or triplets, where the notes fit
  them clearly better).
* **MIDI mode** (`Shift+M`, or under *Adjustments & Effects*): a
  chiptune whose notes can be found (the same tracks as the guitar tab)
  plays them as MIDI through the SoundFont, crossfading from the chip and
  back again as it is turned on and off. Pick the instruments
  there too: the original ones (each chip channel's nearest General MIDI
  instrument), piano, strings, rock band, jazz combo,
  brass band or music box, each giving the tune, the bass and the parts in
  between instruments of their own. The mode stays on from track to track;
  tracks without notes to find play as they are. The notes are worked out
  in the background the first time (the chip plays meanwhile, the button
  pulsing), and the MIDI follows the chip's loudness and its fade.
  With a SoundFont Chippy exported from the track's samples (see
  *SoundFont* under export), the original instruments are the track's
  own: each part plays its own sample, and each drum its own key in the
  kit, as the MIDI exported beside it does (the other styles keep the
  track's own drums). A SNES track's parts keep their voices' balance and
  place between the speakers, panning as the game pans them (the drums
  stay in the middle). Chippy always starts with it off. A tab file that
  [Tabby](https://github.com/singularity098/Tabby) imported from a
  chiptune or module keeps the original music in it (Guitar Pro 5 after
  the end of the file, compressed MusicXML in its zip): it plays that
  original, as the game plays it, with its tab in the tab view, and MIDI
  mode plays the tab through the SoundFont instead.
* On the desktop the lyrics come up in a panel under the album art, the
  art squeezed upwards to make room and the playlist still in use beside
  it; the arrow, `L` or `Esc` collapses it again. The tab takes the
  player's place. On a phone both slide up over the player and slide back
  down with the arrow, a drag or `Esc`. They share one button: a track
  whose notes can be found shows the guitar tab's, any other the lyrics'
  (greyed out when it has none). A track with both (a karaoke MIDI file,
  or one with an `.lrc` beside it) shows the two buttons.
* **Open a file** with the button at the top of the file browser
  (`Ctrl+O`), or drop files on the window: the first plays, the rest join
  the playlist.
* **Open a web address** (the chain button at the top of the file browser,
  on Android too): type or paste the `http` or `https` address of a music
  file or an archive, or of a page that plays something: a YouTube video, a
  song on SoundCloud or Bandcamp, and what is on some thousand other sites
  [yt-dlp](https://github.com/yt-dlp/yt-dlp) knows. From a page only the
  sound is taken, where the site has it apart. It is downloaded whole, then
  plays like any other file (an archive opens in the browser), so seeking
  and every format work. Until it plays, the player says how far it is in
  the title's place (and the browser under the address), with a button to
  stop it.
  Music, from a page or by its own address, is held in memory only, never
  saved (up to 1 GB, 512 MB on Android), until it leaves the playlist; so
  the next start doesn't bring it back. Where a page has it in many small
  pieces (YouTube mostly doesn't), yt-dlp puts each piece in a file for the
  moment it takes to pass it on: in memory too on Linux, but on disk on
  Windows and Android, which have no such folder.
  Archives and disc or cartridge images (up to 2 GB each), which are read
  as files, are kept in a `remote` folder beside the settings, the oldest
  cleared once they pass 1 GB.
  Playlists and live streams (internet radio) aren't opened.
  * *Use a cookies.txt*, under the address, is for sites you have to be
    signed in to: a file exported from your browser (extensions do it, in
    the Netscape format). It is used for that address only, and never
    changed or kept.
  * The desktop downloads yt-dlp (some 40 MB) and
    [QuickJS](https://github.com/quickjs-ng/quickjs), which YouTube needs,
    the first time a page is opened, checked against their checksums, into
    a `yt-dlp` folder beside the settings. On Android they are in the APK,
    as Android runs no downloaded programs. Sites change often: when one
    fails and yt-dlp is over a week old, a newer one is fetched and tried.
* **Album art** on the right: an embedded picture, or `cover.jpg`,
  `folder.jpg`, `front.jpg`, `album.jpg`, `albumart*.jpg`, `artwork.jpg`
  and similar next to the music (any image as a last resort). For music in
  an archive, images in the archive and next to it (including one named like
  the archive) are used.
* **Bottom bar**: now playing (thumbnail, title, artist and album),
  stop, shuffle, previous/play/next, repeat (off/all/one), the times, a live
  spectrum, the guitar tab or lyrics, *Mute
  Instruments* (a line parting into three), *Adjustments & Effects*, and
  volume. The timeline is the line along its top edge, from side to side:
  click or drag anywhere on it. (Android's player fills the screen and has no
  such bar, so there the timeline stays between the spectrum and the
  transport.)
  In a small window, or one zoomed in, the least important give way first:
  the spectrum shrinks and goes, then Stop, then the guitar tab or lyrics
  and *Adjustments & Effects* (their keys still work), so the volume and
  *Mute Instruments* always stay in view.
* **Adjustments & Effects** (three faders and a sparkle, in the bottom
  bar; on Android under the timeline, beside the guitar tab or lyrics):
  one panel with what changes how a track is played: the speed, the
  pitch, MIDI mode and its instruments, and the equalizer. It stays
  open while they are tried by ear, and its button is lit while the speed,
  the pitch, MIDI mode or the equalizer is changing the sound. The mouse wheel over one
  of its drop-downs steps through the choices. *Reset*, at the top, puts
  all of it back to normal: 1×, ±0, MIDI mode off, and the equalizer off
  with every bar at 0.
* **Playback speed** (under *Adjustments & Effects*, or `<` and `>`): from
  0.25× to 2× in quarters, with the pitch kept (by
  [Signalsmith Stretch](https://github.com/Signalsmith-Audio/signalsmith-stretch)),
  heard at once. Every start plays at 1×.
* **Pitch** (under *Adjustments & Effects*, or `{` and `}`): shifts
  everything up or down by semitones, up to an octave either way, keeping
  the speed (also by Signalsmith Stretch), heard at once. *Reset* (on
  the desktop, a click on the number) goes back to ±0. Every start plays as
  it is. Two switches in *Settings*, under *Playback*, choose how the shift
  is made, both kept between starts:
  *Keep formants* keeps the resonances that give voices and instruments their
  character where they were, so a shift doesn't make them sound smaller or
  bigger; *Keep highs* moves what is above about 8 kHz rather than scaling it,
  keeping more of the brightness.
* **Equalizer** (under *Adjustments & Effects*): ten upright bars, from
  31 Hz to 16 kHz, each up to 12 dB either way, heard at once. It is off
  until its switch is turned on (and off again at a start with every bar
  at 0). The switch turns it off and on and leaves the bars where they stand; *Flat* sets them
  all to 0, a double click (a double tap) just one. What is raised is held
  back from clipping. Both the bars and the switch are kept between starts.
  It is for listening only: exports are made without it.
* **Settings (right edge, or the gear)**: music folders (typed, or picked
  with *Choose…*; the arrows put them in the order the browser lists
  them; see [Network shares](#network-shares)), browser behaviour,
  the length and fade of chiptunes that loop forever, vgmstream loop count,
  emulation options, the theme (Carlita's eleven), fullscreen, artwork
  preference, spectrum bar count, a volume to start at every time
  (off unless turned on), and ReplayGain. Everything applies at once and is kept
  in `~/.config/chippy/settings.json` (on Windows
  `%APPDATA%\chippy\config\settings.json`, or the `chippy-settings` folder
  beside `chippy.exe` in the portable zip). Each start begins in the music folder
  with an empty playlist.
* **ReplayGain** (in Settings, off at first): files tagged with their
  loudness play equally loud, each track by itself (*By track*) or keeping
  an album's quiet and loud tracks as they were (*By album*). The gain
  comes from the `REPLAYGAIN_*` tags of MP3, FLAC, Ogg, M4A, APE, WavPack,
  WMA... and PSF-family files, Opus's `R128_*` tags, or a CUE sheet's `REM
  REPLAYGAIN_*` lines. A file with only one of the two gains uses it for
  both, and where the peak is tagged a boost stops short of clipping it.
  Chippy doesn't measure loudness itself, so untagged files (most
  chiptunes) play as they are. A change is heard at once; exports are
  never altered.
* **MIDI**: plays at once through the built-in SoundFont,
  [GeneralUser GS](https://www.schristiancollins.com/generaluser) by
  S. Christian Collins (General MIDI and Roland GS; its licence is in
  `assets/soundfont`); choose a folder of SF2 SoundFonts in Settings for
  others. The built-in one stays in the list beside them. The SoundFont in
  use can change while a song plays (the drop-down in Settings, or `[` and
  `]`); the song crossfades to it.
* **Mute instruments** of MIDI, tab files and chiptunes: for these the *Mute
  Instruments* button (below) opens on an *Instruments* tab listing the
  track's own parts, each with its icon and **M** and **S**, as in the guitar
  tab (the two share what is muted). Nothing is downloaded or separated. It
  covers what the guitar tab can mute: MIDI and tab files, NSF, SPC, Game
  Boy, VGM of the FM and PSG chips, PC Engine, AY, KSS, SAP, SID and module
  files, and other chiptunes in MIDI mode. Separating (below) is there too,
  on the *AI separation* tab.
* **Mute instruments** in any recording, or set how loud each is: the *Mute
  Instruments* button (a line parting into three; by the volume, on Android
  under the timeline) lists the instruments, and is lit while any is muted, soloed or
  made louder or quieter.
  *Reset* puts everything back as it was (greyed while it already is).
  Each has a **M** (mute) and an **S** (solo) button, as in a DAW: M takes it
  out of what plays (the drums, say), and S plays it alone (with any others
  soloed; a solo wins over a mute). The fader beside it goes from silent to 12 dB louder (0 dB is
  as it was; a click or tap on the level goes back there). A neural
  network, run on your own computer or phone, tells them apart, so it works
  on an MP3 as on a chiptune. The networks are optional downloads, chosen at
  the bottom of the list (the bin beside one deletes it):

  | Model | Tells apart | Download |
  | --- | --- | --- |
  | Demucs v4, 6 instruments | drums, bass, vocals, guitar, piano, the rest | 137 MB |
  | Demucs v4, 4 instruments | drums, bass, vocals, the rest (cleaner) | 166 MB |
  | Spleeter | drums, bass, vocals, the rest (rougher, much faster) | 79 MB |

  On the desktop the first one also brings the library that runs them, ONNX
  Runtime (17 to 28 MB; the APK has it inside). The sound never
  stops for it: the original plays until the instruments are ready and fades
  into them (paused, they are made from where it stopped), when it is turned on in the middle of a track as for a new one
  or a seek, and the player says so under the title meanwhile. A computer
  needs a few seconds; where separating is slower than playing (Demucs on
  many phones), the original plays until enough is ready for the rest of the
  track, and the line says how long. While music plays the separation takes
  only two of a computer's threads (more if that can't keep ahead: a
  quarter of them, or all where there are fewer than 8) and gives
  way to everything else, so that other music software keeps up; exports use
  them all. It still shares the computer's memory and caches, which no
  priority changes, so **to play along through a guitar plugin, pause first**:
  paused, the whole of a recording is separated (the player says how much is
  done), and it is kept while the track is loaded. Playing it then, again
  from the start or a part at a time takes no more separating. Up to 10
  minutes are kept on a computer (some 85 MB a minute with six
  instruments) and 3 on Android, where memory is scarcer. Chiptunes and MIDI
  files, whose sound can change as they play, are separated only a little
  ahead. *Use the graphics card*, under the models once there is one,
  moves it off the processor: an optional download (8 MB, 19 MB on Windows)
  for any card with Vulkan (Linux; its driver and `libvulkan.so.1` are all it
  needs, not ROCm or CUDA) or Direct3D 12 (Windows). Each model is tried on
  the card first; one that comes out wrong, or too slowly, stays on the
  processor, and the row says why. A graphics card takes no priorities from
  Chippy, and a busy one can hold up other music software more than the
  processor does; pausing first helps there too. While instruments are separated a pill
  beside the track says where that runs: a green *GPU* or an amber *CPU*
  (on the desktop, point at it for why). The graphics card is for the
  desktop only: there is no such library for Android, where the separation
  uses half the cores, 4 at most, and the pill always says *CPU*.
  No separation is perfect: traces of what is muted stay, and
  networks trained on songs do best on songs. What is muted and the faders
  stay from track to track of a playlist, and go back when a file that isn't
  in it is played, when files are opened from outside Chippy (or dropped on
  it), and at each start. *Export* has a list of its own, without the
  faders, for files without those
  instruments (they come out at 44.1 kHz), and *Separate Files* there gives
  each instrument heard a file of its own: `01 Song (Drums).flac`,
  `01 Song (Bass).flac`, all six with nothing muted or soloed. On Windows, ONNX Runtime needs
  Microsoft's [Visual C++ Redistributable](https://aka.ms/vs/17/release/vc_redist.x64.exe),
  which most computers have; Chippy says so if it is missing.
* **Media keys** and the desktop's player controls work (MPRIS on Linux,
  the media overlay on Windows).
* **Touch**: panels follow a swipe, lists scroll with a finger (on a
  desktop's touch screen too, while a mouse still drags rows), everything is
  finger-sized, and a tap opens a file or folder in the file browser and
  plays a track in the playlist, where a mouse double-clicks (Chippy tells
  a finger from a mouse by itself; in the file browser a single click
  opens too, unless *Open with a single click* is off in Settings).
* **Zoom**: text and controls grow with `Ctrl+plus` and shrink with
  `Ctrl+minus` (`Ctrl+0` resets), with `Ctrl` and the mouse wheel, or with
  *Zoom* in Settings.
* **Wayland**: on a Wayland desktop Chippy runs through XWayland, where
  dropping files on the window and the window's icon work (the toolkit
  supports neither natively yet). *Native Wayland window* in Settings, or
  `CHIPPY_WAYLAND=1`, runs it natively; it then installs a desktop entry
  and icon in `~/.local/share` if none is installed, so the taskbar shows
  Chippy's icon. Double-click the title bar to maximise or restore.
* **The window** opens as it was left: its size and place (where the window
  system says; Wayland does not), maximised, or fullscreen. In fullscreen
  the title bar comes in when the mouse rests on the top edge, as the
  sidebars do. Maximised or fullscreen, the pointer thrown into the
  top-right corner lands on the close button.

Keys: `Space` play/pause, `←`/`→` seek 5 s (`Shift` 30 s), `↑`/`↓` volume,
`N`/`P` next/previous, `S` shuffle, `R` repeat, `M` mute, `Shift+M` MIDI
mode, `L` lyrics, `T` guitar tab, `<`/`>` slower/faster, `{`/`}` pitch down/up, `[`/`]` SoundFont,
`B` (or `Tab`) browser, `,` settings, `Ctrl+O` open a file, `Ctrl+F` search
(opens the browser at your home folder, typing in the search box; on Android
too, with a keyboard),
`Ctrl+plus`/`Ctrl+minus` zoom, `F11` fullscreen, `Esc` closes panels. In the
browser: arrows, `Page Up`/`Page Down`, `Enter`, `Backspace` (up),
`Alt+←/→` or the mouse's side buttons (back and forward), `F5`.

Command line:

```
chippy [--fullscreen|--windowed] [FILE or FOLDER]
```

A file plays at once with the rest of its folder (unless turned off in
Settings); dropping a file on the window does the same. With Chippy already
open, the file plays in that window, which comes to the front (turn off
*Allow only one instance* in Settings for a window each time).

## Network shares

A music folder can be a Windows / Samba network share, on the desktop and on
Android (which goes about it differently, see below). On the desktop, type it in
Settings as `smb://server/share` (or `smb://server/share/folder`), or
pick a share's folder with *Choose…*. It is opened the way the desktop's
file manager opens it, with the logins it has saved, so nothing else
needs setting up: on KDE through kio-fuse (as Dolphin hands remote files
to other programs; the passwords are those Dolphin keeps in KWallet), on
GNOME and others through GVfs (`gio mount`, the keyring's passwords).
Install `kio-fuse` (KDE) or `gvfs-smb`/`gvfs-backends` (GNOME) if your
distribution left it out. On Windows the share is read as
`\\server\share`. The browser and Settings show a share with a
network drive icon and its `smb://` address.

Above the browser, shares get a line of their own below the local music
folders. A share can take a few seconds to answer while its disks spin
up: the browser stays usable, and a spinner turns on what was clicked
(and in the path bar) until it does, as it does on a track slow to start
over the network. Chippy doesn't wake shares when it starts: if the last
session's playlist had any tracks on a share, it starts with an empty
playlist instead.

**On Android**, *Add a network share…* (in the browser's menu and in Settings)
asks for the server and share, a user name and a password (or none, for a share
open to everyone). Android mounts no shares for apps and has no place where
apps share such logins, so Chippy speaks SMB 2 and 3 itself
(`crates/smb-shares`). The password is encrypted with a key that the Android
Keystore holds and never gives out, in the app's own folder, which other apps
can't read and backups leave out. Settings lists the servers signed in to, and
forgets them. A SoundFont folder, a ROM folder and exports have to be on the
phone itself.

## Downloads

No GitHub account needed:

- [Latest release](https://github.com/singularity098/chippy/releases/latest)
- [Development build](https://github.com/singularity098/chippy/releases/tag/dev): the newest code, less tested

Once a day the desktop app looks whether there's a newer build and shows a
notice that opens its release page; turn that off, pick development builds or
check at once with Check Now in About. It never downloads or installs anything. The
Android app doesn't check: look at the pages above. (It uses the network
only to download the models of *Mute Instruments* when asked to, for
music opened by its web address, and for network shares.)

GitHub Actions builds every package on every push, kept as workflow
artifacts on the run's page (the *Artifacts* section of the Actions tab).
A passing build of main replaces the `dev` pre-release, and a `v*` tag makes a
release. Packages are named
`Chippy-<version>-<platform>-<architecture>`; builds between releases carry
the commit in the version.

For **Linux** (x86_64) it is one `.tar.gz`
(`.github/workflows/release.yml`). FFmpeg, mpg123 and libvorbis are built
into the binary, so it does not depend on the FFmpeg version your system
has. It needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36 and
later) and, as desktop distributions have, ALSA, fontconfig and xkbcommon.
The package's `install.sh` adds Chippy's file-type
icons and mime types (in `assets/file-icons`: one icon per family of formats,
such as *VGM* for all video game music, *MOD* for tracker modules, *MIDI*,
*ADLIB*, *SID*, and one per common format and playlist type) to your
desktop for you, or for everyone with `PREFIX=/usr`.

For **Windows** (10 or 11, x86_64) it is an installer and a portable zip
(`.github/workflows/windows.yml`):

* **Installer** (`Chippy-<version>-windows-x86_64.exe`): installs for you alone by default,
  with no administrator prompt (into `%LOCALAPPDATA%\Programs\Chippy`), or
  for everyone on the PC. It adds a Start menu entry, optionally a desktop
  one, and lists Chippy under *Open with* for chiptunes, modules and other
  music and playlists without changing your default player, with Chippy's file icons (one per
  family of formats, as on Linux). A new version installs over
  the old one. Uninstall it from *Settings → Apps*: it then asks whether to
  delete your settings too (no, by default; a silent uninstall keeps them).
* **Portable zip** (`Chippy-<version>-windows-x86_64.zip`): unzip anywhere and run `chippy.exe`. Settings stay in
  the `chippy-settings` folder beside it, so deleting the folder removes
  everything (delete just `chippy-settings` to keep them in your profile
  instead).

Neither is code-signed yet, so Windows SmartScreen warns the first time:
*More info → Run anyway*.

For **Android** (arm64, Android 8 or newer) it is an APK,
`Chippy-<version>-android-arm64.apk` (`.github/workflows/android.yml`):
unzip the artifact and open the `.apk` on the phone (allow installing from
that app when asked). CI signs every build with the same release key
(kept in the repository's secrets), so a new one installs over the last without
losing settings. Builds made before 23 December 2026 used another key: uninstall
one of those once before installing a newer one.

### On Android

The Android app has its own interface, written in Jetpack Compose with
Material 3 (Chippy's themes and font included) over the same Rust engine,
so it scrolls, animates and responds the way Android apps do. The player
fills the screen: the cover, the title, the spectrum, the timeline and the
transport, with what comes next at the bottom (a tap there, or on the
title, opens the playlist; on the last track the card still shows, as the
way to the playlist). Turned sideways, the cover and the controls sit side
by side. The file browser (the side panel button, top left, or a swipe in from
the left) and the settings (the gear, top right, or a swipe from the right)
slide in as panels that follow the finger and come nearly across the
screen; a tap on the strip of player left beside them, a swipe back, or
the back button or gesture closes them, as does the browser's button, top
left, its arrow now pointing back. In the browser, back retraces the
folders you opened first. A tap opens a folder or plays a track with the rest of
its folder (a setting makes it play alone). A long press picks a row,
and taps then pick more (the bar at the top counts them, picks them all,
or lets them go): play them all as the playlist, add them to it, or
export them (a folder's music, below it too; a game's songs), to a
SoundFont as on the desktop, for one. A tap on a
level of the path goes there, and one beside them, or on the pencil, has it
typed, with the folders in it offered to tap. As on the desktop, a row has
back, forward, up, refresh, home and the eye (show every file), and one box
under the path searches or filters, with the same two buttons. Search looks through the whole music folder you are
in (outside your music folders, below the folder).
As on the desktop, it looks inside an archive only when you are in it, and
then searches that archive.
In the playlist, swipe a track away to remove it, or pick several with a
long press and remove or export them together; a track's menu shows it in the
browser, its properties, or exports it. Under the timeline, one button
shows the playing track's guitar tab, or its lyrics if its notes can't be
found (and both buttons if it has both), over the player with a small transport below them; the
tab has the desktop's standard notation, tuning of your own and tap to
play from a note. Beside it, the line parting into three is *Mute
Instruments*, and the faders open *Adjustments & Effects* (the speed, the
pitch, MIDI mode and the equalizer).

At the first start Chippy asks for *All files access*, as the file browser
reads folders anywhere in shared storage (it starts in *Internal storage*;
add music folders in Settings, or from the browser's menu). Music keeps
playing with the screen off or another app in front, with the usual media
notification, lock-screen and headset controls; a call or unplugged
headphones pause it. When the system moves the sound elsewhere (to
Bluetooth, say) Chippy reopens its output and carries on. Back from the player sends Chippy to the background;
swiping it away from the recent apps stops it.

## Building

The decoders are C/C++ libraries vendored as git submodules, so clone with
them:

```bash
git clone --recursive https://github.com/singularity098/Chippy
```

You need Rust (1.88+), CMake, pkg-config, a C/C++ compiler, and on Linux
the ALSA, xkbcommon and fontconfig headers, plus mpg123, libvorbis and
FFmpeg for vgmstream and libopus for Opus in WebM and exporting Opus (without it, the
bundled Opus source is built):

```bash
sudo apt install cmake clang pkg-config libasound2-dev libxkbcommon-dev libfontconfig-dev zlib1g-dev \
  libmpg123-dev libvorbis-dev libavformat-dev libavcodec-dev libavutil-dev libswresample-dev libopus-dev
```

```bash
cargo run --release
```

### Windows

The Windows build is cross-compiled from Linux with MinGW-w64, as the
workflow does (its POSIX-threads compilers, for the emulators' C++):

```bash
sudo apt install cmake pkg-config mingw-w64
sudo update-alternatives --set x86_64-w64-mingw32-gcc /usr/bin/x86_64-w64-mingw32-gcc-posix
sudo update-alternatives --set x86_64-w64-mingw32-g++ /usr/bin/x86_64-w64-mingw32-g++-posix
rustup target add x86_64-pc-windows-gnu
packaging/build-codecs.sh windows
CHIPPY_CODECS=$PWD/build/codecs/windows LIBOPUS_STATIC=1 LIBOPUS_NO_PKG=1 \
  cargo build --release --target x86_64-pc-windows-gnu --no-default-features
```

`chippy.exe` is in `target/x86_64-pc-windows-gnu/release/`; it needs no
DLLs beyond Windows' own. `--no-default-features` draws with femtovg, as
Skia has no prebuilt library for MinGW. The installer is made with
[Inno Setup](https://jrsoftware.org/isinfo.php) 6.3 or newer, on Windows:
`iscc /DAppVersion=0.1.0 /DSourceDir=<folder with chippy.exe, README.md and
LICENSE> packaging\windows\chippy.iss`.

### Android

The app is two halves: the Rust engine (`crates/chippy-android`, built as a
`cdylib` with cargo-ndk, the same playback engine and decoders as the
desktop's), and the Compose UI in Kotlin (`android/`), which calls the
engine through bindings [UniFFI](https://mozilla.github.io/uniffi-rs/)
generates from it. `build-apk.sh` does all of it. You need the Android SDK
(platform 35, build-tools 35) and NDK (r27), JDK 17+, Gradle 8, the Rust
target and cargo-ndk:

```bash
rustup target add aarch64-linux-android
cargo install cargo-ndk
export ANDROID_HOME=~/Android/Sdk ANDROID_NDK_HOME=~/Android/Sdk/ndk/27.2.12479018
android/build-apk.sh          # or: android/build-apk.sh debug
```

The first run builds FFmpeg, mpg123, libvorbis and libogg for vgmstream
into `build/codecs` (`packaging/build-codecs.sh`, a minute or two). The APK is
in `android/app/build/outputs/apk/`. Once the script has run, `android/` opens
in Android Studio as it is (the engine and its bindings are in place; run the
script again after changing the Rust side). `cargo test -p chippy-android`
drives the engine on the desktop as the app does.

### Renderer and static codecs

To build the Linux binary as the release does, with FFmpeg, mpg123 and
libvorbis linked in statically:

```bash
packaging/build-codecs.sh linux
CHIPPY_CODECS=$PWD/build/codecs/linux LIBOPUS_STATIC=1 LIBOPUS_NO_PKG=1 cargo build --release
```

The Skia renderer is used by default (it antialiases best); its prebuilt
binaries are downloaded during the build. Where that is not possible, build
with `--no-default-features` to use femtovg. `SLINT_BACKEND=winit-software`
runs without OpenGL.

## Layout

```
crates/
  chippy/          the desktop app: Slint UI (ui/) and what drives it
  chippy-android/  the Android app's engine: the same logic with no UI,
                   exposed to Kotlin through UniFFI (a cdylib)
  chippy-engine/   playback, shared by both: audio output, player thread,
                   resampling, spectrum, album art, exporting, muting
                   instruments (stems/)
  chippy-core/     no UI: virtual file system (folders, archives, disc
                   images, multi-track files), decoders, tags, album art,
                   playlist, settings
  smb-shares/      reads network shares for Android (the same crate is in
                   Viddy: change both)
  chippy-tab/      MIDI files and chiptunes imported as guitar tab, for
                   Tabby (chippy-core's notes, fingered and put in bars)
  uniffi-bindgen/  generates chippy-android's Kotlin bindings
  adplug-sys/      third_party/adplug and libbinio (AdLib music, with
                   Nuked OPL3)
  gme-sys/         builds third_party/game-music-emu
  vgmstream-sys/   builds third_party/vgmstream, with mpg123, libvorbis and
                   FFmpeg (the system's, or static ones from
                   packaging/build-codecs.sh)
  lazyusf-sys/     builds third_party/lazyusf2
  aosdk-sys/       third_party/aosdk (PSF, PSF2, SSF, DSF, QSF)
  gsf-sys/         third_party/mgba-gsf (GSF)
  twosf-sys/       third_party/vio2sf (2SF)
  wsr-sys/         third_party/wsr (WSR)
  sidplayfp-sys/   third_party/libsidplayfp (SID)
  ymfm-sys/        third_party/ymfm (Yamaha FM chips: S98, VGMs GME can't play)
  stretch-sys/     third_party/signalsmith-stretch (playback speed and pitch shift)
  speex-sys/       third_party/speex (Speex)
  xmp-sys/         third_party/libxmp (tracker modules)
  archive-sys/     third_party/libarchive (RAR, RSN)
(The tablature crate, notes, beats and bars, guitar tab fingering, Guitar
Pro and MusicXML read and written, lives in
[Tabby](https://github.com/singularity098/Tabby), the tab editor; Cargo
fetches it from there. chippy-core re-exports it as notes::{tab, score, ...}.
Its `vgmstream` feature, on by default, can be turned off where only notes
are wanted.)

fuzz/              fuzz targets for the file readers (see Fuzzing)
android/           the Android app: the Compose UI, media session and
                   playback service in Kotlin (Gradle), and build-apk.sh
```

`cargo run -p chippy-core --example probe -- PATH` lists a path the way the
browser does, with each track's tags;
`cargo run -p chippy-core --example decode -- FILE` decodes a file to the
end to check that it plays.

### Fuzzing

`fuzz/` holds [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz)
targets that feed Chippy made-up and broken files: `decode` lists a
file's tracks and tags and plays a second of each of two tracks, the way a
file is opened; `archive` looks inside archives and disc images as the
browser does; `text` reads playlists, lyrics and PSF tags; `tab_import`
imports a MIDI file or chiptune as tab (for Tabby). Each input is an
extension, a NUL and the file's bytes, so the file's name is fuzzed too.
Run them now and then, by hand (nothing runs them on a schedule):

```bash
rustup toolchain install nightly
cargo install cargo-fuzz
cd fuzz
cargo +nightly fuzz run -O decode corpus/decode seeds -- -max_total_time=1200 -timeout=10
```

or from GitHub: Actions, *Fuzz*, *Run workflow* (pick a target and how
long; files that crash it are kept as the run's `fuzz-artifacts`). A crash
is replayed with `cargo +nightly fuzz run -O decode artifacts/decode/crash-...`.
`seeds/` is where each run starts, small files of many formats that
`fuzz/make_seeds.py` writes (with ffmpeg). The emulators' C and C++ are
built with AddressSanitizer too, so their buffer overruns are caught as
well as Chippy's own panics.

The look (fonts, colours, themes, icons, the edge strips and sliding panels)
follows [Carlita](https://github.com/singularity098/Carlita).

## Licence

Chippy's own code is under the [MIT licence](LICENSE). The app as a whole
(the packages, and what `cargo build` makes) is under the GPL 3
([licenses/GPL-3.0.txt](licenses/GPL-3.0.txt)), because some of the players
built into it are under the GPL, and Slint is used under its GPL-3.0 option.

The vendored libraries keep their own licences: Game Music
Emu is LGPL-2.1, lazyusf2, vio2sf, Mednafen and libsidplayfp are GPL-2.0+,
the Audio Overload SDK is BSD with MAME-licensed parts, mGBA is MPL-2.0,
libxmp is MIT, libarchive is BSD, vgmstream is ISC-style, ymfm is BSD-3-Clause,
Signalsmith Stretch is MIT, libspeex is BSD-3-Clause, AdPlug, libbinio and
Nuked OPL3 are LGPL-2.1, libFLAC is BSD, LAME is LGPL-2.0+. RustySynth is
MIT; the built-in GeneralUser GS SoundFont has its own licence
(`assets/soundfont/GeneralUser-GS-LICENSE.txt`). The DS sound
player is a port of Naram Qashat's SSEQ Player (BSD), after fincs' FeOS
Sound System; the GBA engine search follows saptapper (LGPL-3.0). The Linux
and Windows packages and the APK also carry mpg123 (LGPL-2.1), libvorbis and libogg
(BSD) and FFmpeg (built under the GPL). The Jost font
is under the SIL Open Font Licence (`assets/fonts/OFL.txt`).

*Mute Instruments* uses ONNX Runtime (MIT; downloaded from its PyPI package
on the desktop, inside the APK on Android), its WebGPU plugin for the graphics
card (MIT; downloaded the same way, on the desktop only) and models downloaded from Hugging
Face, checked against the hashes in `crates/chippy-engine/src/stems/fetch.rs`:
[Demucs v4](https://github.com/adefossez/demucs) by Alexandre Défossez (MIT),
as converted in [htdemucs-6s-onnx](https://huggingface.co/StemSplitio/htdemucs-6s-onnx)
and [htdemucs-onnx](https://huggingface.co/StemSplitio/htdemucs-onnx), and
[Spleeter](https://github.com/deezer/spleeter) by Deezer (MIT), as converted in
[spleeter-4stems-onnx](https://huggingface.co/Best-Practice/spleeter-4stems-onnx)
(Apache-2.0).

*Open a web address* uses [yt-dlp](https://github.com/yt-dlp/yt-dlp)
(Unlicense) and [QuickJS-ng](https://github.com/quickjs-ng/quickjs) (MIT),
downloaded on the desktop; the APK carries them and Python (PSF licence) by way
of [youtubedl-android](https://github.com/JunkFood02/youtubedl-android) (GPL-3.0).

<p align="center">
  <sub>Chippy is free software by</sub><br><br>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/lunar-magma/lunar-magma-dark.svg">
    <img src="assets/lunar-magma/lunar-magma-light.svg" alt="Lunar Magma" width="200">
  </picture>
</p>
