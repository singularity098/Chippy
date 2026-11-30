# File-type icons

The "Waveform" family: dark paper with a folded corner, a waveform in the
format's colour and the extension underneath. One icon per extension Chippy
plays (`assets/file-icons/svg`, `.ico` for Windows in `assets/file-icons/ico`,
`index.csv` lists them all).

`make.py` generates everything (needs `pip install fonttools cairosvg`):
the icons, `packaging/linux/chippy-music.xml` (mime types) and
`packaging/linux/icons/` (icon theme), the `MimeType=` line of
`chippy.desktop`, and `packaging/windows/filetypes.iss` (one file type with
its icon per extension). Run it after adding a format to `formats.rs`
(extensions from vgmstream are in `vgmstream-extensions.txt`).
