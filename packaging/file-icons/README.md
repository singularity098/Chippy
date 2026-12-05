# File-type icons

The "Waveform" family: dark paper with a folded corner, a waveform in the
format's colour and a label underneath (playlists show a list instead of the
waveform). Formats are grouped into families that share one icon, one Linux
mime type and one Windows file type, labelled *VGM* (every video game format:
GME, PSF and the other rips, vgmstream's hundreds, S98...), *SID*, *MOD*
(tracker modules), *MIDI* (and DMX MUS, XMIDI, HMP...), *ADLIB* and *CD* (`FAMILIES` in `make.py`). The well-known common formats (MP3, FLAC,
Ogg...) and the playlists (M3U, M3U8, PLS, XSPF, WPL) keep an icon each with
their extension. Icons are in `assets/file-icons/svg`, `.ico` for Windows in
`assets/file-icons/ico`; `index.csv` lists every extension and its icon.

Each icon's waveform has a colour of its own (`COLOURS` in `make.py`): the
codecs in cool blues, cyans, greens and violets, the chip and retro families
in warm reds, oranges and pinks. Related formats share a band of hues (MPEG,
AAC/MP4, Ogg, lossless, PCM, playlists...), and no two icons are closer than
0.03 in OKLab. A new icon needs an entry there, or `make.py` stops.

`make.py` generates everything (needs `pip install fonttools cairosvg`):
the icons, `packaging/linux/chippy-music.xml` (mime types) and
`packaging/linux/icons/` (icon theme), the `MimeType=` line of
`chippy.desktop`, and `packaging/windows/filetypes.iss` (one file type with
its icon per extension). Run it after adding a format to `formats.rs`
(extensions from vgmstream are in `vgmstream-extensions.txt`).
`make.py --no-render` skips drawing the icons (no fonts or cairosvg needed)
and regenerates only the mime types, Linux icons, desktop entry and Windows
file types from the icons already in `assets/file-icons/svg`.

## Linux mime types

`system-mime.tsv` is a snapshot of the file types a Linux desktop already
defines (shared-mime-info, KDE, LibreOffice...), written by
`snapshot-system-mime.py` from `/usr/share/mime/packages`; rerun it on an
up-to-date desktop now and then. `make.py` sorts every extension against it:

- **The system has an audio type for it** (FLAC, MP3, Ogg, tracker
  modules, MIDI...): Chippy reuses the system's type, adds no glob, and only
  gives it Chippy's icon (repeating the system's description, since the
  first folder that defines a type supplies it). The desktop entry lists the
  type and all its aliases, so Chippy can be the default music player.
- **The system has a non-audio type for it** (`*.svg` images, `*.sig`
  signatures, ROMs, source code...): Chippy leaves the extension alone,
  except for the music formats in `OURS_FIRST` (SPC, SAP, GSF, AMF, SMF),
  whose globs get weight 60 to win over the rarely seen system types, and
  those in `MAGIC` (XMIDI's `*.xmi`, shared with UML), whose first bytes
  decide.
- **Nobody claims it**: the extension goes to its family's type of Chippy's
  (`audio/x-chippy-game`, `audio/x-chippy-module`, `audio/x-chippy-midi`...),
  or, for a common format, its own `audio/x-<ext>`.
- **Playlists** keep the system's types (`audio/x-mpegurl`, `audio/x-scpls`,
  `application/xspf+xml`, `application/vnd.ms-wpl`...), given Chippy's
  icons.

Icon names start with `chippy-` (`chippy-game`, `chippy-flac`).
KDE's icon loader shortens a name it can't find in the current icon theme
(`audio-x-vgm` → `audio` → `audio-x-generic`) before it looks in hicolor, so
an `audio-*` icon installed in hicolor loses to Breeze's generic audio icon.
A `chippy-` name never shortens to a generic icon, so Chippy's icons show
under any icon theme.

On Linux the tab formats (Guitar Pro, MusicXML, Power Tab, TablEdit) are left to Tabby: Chippy
defines no mime types or icons for them and its desktop entry doesn't list
Tabby's types, so file managers never offer Chippy for tab files (it still
opens them from its own file browser). Windows likewise:
Chippy registers no tab file types there either.

## Windows file types

`packaging/windows/filetypes.iss` registers one file type (ProgId) per
family (`Chippy.GameMusic`, `Chippy.TrackerModule`...) and one per common
format and playlist (`Chippy.mp3`, `Chippy.m3u`...), and lists it under each
extension's *Open with*, never taking an extension over. An extension is
registered where Linux gives it a type (so not `.svg`, `.sig`, ROMs or
videos), plus cue sheets and CD images; never the tab formats (Tabby's). Installing over an
older version removes the one-per-extension file types it registered.
