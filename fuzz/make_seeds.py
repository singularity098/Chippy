#!/usr/bin/env python3
"""Writes the fuzz targets' starting corpus to fuzz/seeds: small files of
the formats Chippy opens, each as "<extension>\\0<bytes>" (see
fuzz_targets/common.rs). The audio files need ffmpeg on the PATH."""

import io, os, struct, subprocess, sys, tarfile, tempfile, zipfile, zlib

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "seeds")
os.makedirs(OUT, exist_ok=True)
files = {}


def put(name, ext, data):
    files[name] = (ext, data)
    with open(os.path.join(OUT, name), "wb") as f:
        f.write(ext.encode() + b"\0" + data)


def vlq(n):
    out = [n & 0x7F]
    n >>= 7
    while n:
        out.append(0x80 | (n & 0x7F))
        n >>= 7
    return bytes(reversed(out))


# A standard MIDI file: a tempo, a guitar, a little tune, lyrics.
ev = b"\x00\xff\x51\x03\x07\xa1\x20\x00\xff\x58\x04\x04\x02\x18\x08\x00\xc0\x19"
for i, n in enumerate([64, 67, 69, 71, 72, 71, 69, 67]):
    ev += b"\x00\xff\x05\x02la" if i % 4 == 0 else b""
    ev += b"\x00\x90" + bytes([n, 100]) + vlq(240) + b"\x80" + bytes([n, 0])
ev += b"\x00\x99\x24\x7f" + vlq(120) + b"\x89\x24\x00\x00\xff\x2f\x00"
midi = b"MThd" + struct.pack(">IHHH", 6, 0, 1, 480) + b"MTrk" + struct.pack(">I", len(ev)) + ev
put("tune.mid", "mid", midi)
put("tune.kar", "kar", midi)
put("noext.mid", "", midi)

# DMX MUS (Doom): a note on and off, then the end.
score = b"\x10\x3c\x80\x40\x00\x60"
put("doom.mus", "mus", b"MUS\x1a" + struct.pack("<HHHHHH", len(score), 16, 1, 0, 0, 0) + score)

# A ProTracker module: one sample, one pattern of a few notes.
mod = b"fuzz".ljust(20, b"\0")
mod += (b"square".ljust(22, b"\0") + struct.pack(">HBBHH", 16, 0, 64, 0, 1))
mod += (b"\0" * 30) * 30
mod += bytes([1, 127]) + bytes(128) + b"M.K."
pat = bytearray(1024)
for row in range(0, 64, 4):
    pat[row * 16:row * 16 + 4] = bytes([0x10, 0xD6, 0x10, 0x00])
mod += bytes(pat) + bytes([0, 127] * 16)
put("square.mod", "mod", mod)

# NSF: a header and an init and play routine that only return.
nsf = b"NESM\x1a\x01\x02\x01" + struct.pack("<HHH", 0x8000, 0x8000, 0x8001)
nsf += b"fuzz".ljust(32, b"\0") * 3 + struct.pack("<H", 16666) + bytes(8)
nsf += struct.pack("<H", 20000) + b"\0\0" + bytes(4)
nsf += b"\x60\x60" + bytes(64)
put("tune.nsf", "nsf", nsf)

# A VGM for the SN76489: a tone, a wait, the end.
body = b"\x50\x8f\x50\x0a\x50\x90\x61\x00\x40\x66"
hdr = bytearray(0x40)
hdr[0:4] = b"Vgm "
struct.pack_into("<IIIII", hdr, 4, 0x40 + len(body) - 4, 0x150, 3579545, 0, 0)
struct.pack_into("<I", hdr, 0x18, 0x4000)
struct.pack_into("<I", hdr, 0x34, 0x0C)
put("psg.vgm", "vgm", bytes(hdr) + body)

# A PSID: load at $1000, init and play that only return.
sid = b"PSID" + struct.pack(">HHHHHHHI", 2, 0x7C, 0, 0x1000, 0x1003, 1, 1, 0)
sid += b"fuzz".ljust(32, b"\0") * 3 + struct.pack(">HBBBB", 0, 0, 0, 0, 0)
sid += struct.pack("<H", 0x1000) + b"\x60\x00\x00\x60"
put("tune.sid", "sid", sid)

# A GBS: an init and play routine that only return.
gbs = b"GBS\x01\x01\x01" + struct.pack("<HHHH", 0x400, 0x400, 0x401, 0xFFFE) + b"\0\0"
gbs += b"fuzz".ljust(32, b"\0") * 3 + b"\xc9\xc9" + bytes(32)
put("tune.gbs", "gbs", gbs)

# DOSBox raw OPL v2: one register write, then a delay.
dro = b"DBRAWOPL" + struct.pack("<HHIIBBBB", 2, 0, 4, 100, 0, 0, 0, 2) + bytes([0, 1]) + b"\x20\x01\x00\x10"
put("opl.dro", "dro", dro)

# A PSF (PlayStation): an empty program, compressed, and tags.
prog = zlib.compress(b"PS-X EXE" + bytes(0x800 - 8))
put("tune.minipsf", "minipsf",
    b"PSF\x01" + struct.pack("<III", 0, len(prog), zlib.crc32(prog)) + prog
    + b"[TAG]title=fuzz\nlength=0:10\nfade=1\n_lib=tune.psflib\n")

# Playlists and lyrics.
put("list.m3u", "m3u", b"#EXTM3U\n#EXTINF:123,Artist - Title\ntune.mid\n../x/y.nsf::2\nhttp://example.invalid/a.mp3\n")
put("list.pls", "pls", b"[playlist]\nFile1=tune.mid\nTitle1=Tune\nLength1=60\nNumberOfEntries=1\nVersion=2\n")
put("list.xspf", "xspf", b'<?xml version="1.0"?><playlist version="1" xmlns="http://xspf.org/ns/0/"><trackList><track><location>file:///a/tune.mid</location><title>T</title><duration>1000</duration></track></trackList></playlist>')
put("list.wpl", "wpl", b'<?wpl version="1.0"?><smil><body><seq><media src="tune.mid"/></seq></body></smil>')
put("song.lrc", "lrc", b"[ar:Artist]\n[ti:Title]\n[offset:+100]\n[00:01.00]one\n[00:02.50][00:05.00]two\n")

# Common audio, a tenth of a second of a tone, through ffmpeg.
with tempfile.TemporaryDirectory() as d:
    for ext, args in [
        ("wav", []), ("flac", []), ("mp3", []), ("ogg", ["-c:a", "libvorbis"]),
        ("opus", ["-c:a", "libopus"]), ("m4a", ["-c:a", "aac"]), ("aiff", []),
        ("wma", []), ("ac3", []), ("au", []), ("voc", []), ("wv", []),
    ]:
        path = os.path.join(d, "a." + ext)
        r = subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i",
                            "sine=frequency=440:duration=0.1:sample_rate=8000",
                            "-ac", "1", "-metadata", "title=fuzz", *args, path])
        if r.returncode == 0:
            put("tone." + ext, ext, open(path, "rb").read())
        else:
            print("ffmpeg could not write ." + ext, file=sys.stderr)

# Archives of a few of the above.
inside = [("music/tune.mid", midi), ("music/square.mod", mod), ("tune.nsf", nsf),
          ("list.m3u", files["list.m3u"][1])]
if "tone.wav" in files:
    inside.append(("tone.wav", files["tone.wav"][1]))
b = io.BytesIO()
with zipfile.ZipFile(b, "w", zipfile.ZIP_DEFLATED) as z:
    for n, data in inside:
        z.writestr(n, data)
put("music.zip", "zip", b.getvalue())
for ext, mode in [("tar", "w"), ("tar.gz", "w:gz")]:
    b = io.BytesIO()
    with tarfile.open(fileobj=b, mode=mode) as t:
        for n, data in inside:
            info = tarfile.TarInfo(n)
            info.size = len(data)
            t.addfile(info, io.BytesIO(data))
    put("music." + ext, ext, b.getvalue())

print(len(files), "seeds in", OUT)
