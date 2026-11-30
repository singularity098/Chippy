import os, re, shutil, csv, sys, struct
from xml.sax.saxutils import escape

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
ICONS = ROOT + '/assets/file-icons'
LINUX = ROOT + '/packaging/linux'
MIMEICONS = LINUX + '/icons/hicolor/scalable/mimetypes'
# --no-render: reuse the icons already in assets/file-icons/svg (no fonts or cairosvg needed) and
# only regenerate the mime types, Linux icon theme, desktop entry and Windows file types
RENDER = '--no-render' not in sys.argv
args = [a for a in sys.argv[1:] if not a.startswith('--')]
PNG = args[0] if args and RENDER else None   # optional: also write 256px PNGs here
for d in ([ICONS + '/svg', ICONS + '/ico'] if RENDER else []) + [MIMEICONS]:
    shutil.rmtree(d, ignore_errors=True); os.makedirs(d)
if PNG: os.makedirs(PNG, exist_ok=True)

if RENDER:
    from fontTools.ttLib import TTFont
    from fontTools.pens.svgPathPen import SVGPathPen
    from fontTools.pens.transformPen import TransformPen
    import cairosvg
    font = TTFont('/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Bold.ttf')
    gs = font.getGlyphSet(); cmap = font.getBestCmap(); upm = font['head'].unitsPerEm

def text_path(txt, size, cx, base):
    s = size / upm; adv = 600 * s; x = cx - len(txt) * adv / 2; d = []
    for ch in txt:
        name = cmap.get(ord(ch))
        if name:
            pen = SVGPathPen(gs, ntos=lambda v: f'{v:.2f}'.rstrip('0').rstrip('.'))
            gs[name].draw(TransformPen(pen, (s, 0, 0, -s, x, base)))
            d.append(pen.getCommands())
        x += adv
    return ' '.join(d)

# ---- groups: (key, label, colour, extensions) in Chippy's own match order ----
GME = "nsf nsfe gbs hes kss ay sap spc vgm vgz gym".split()
COMMON = ("mp3 mp2 mp1 flac wav wave ogg oga m4a m4b mp4 aac alac aif aiff aifc caf mka webm opus wma ac3 "
          "m4r f4a 3gp 3g2 ogx weba mpga ape wv tta tak mpc mp+ mpp shn ra rm au w64 dff dts asf voc amr spx").split()
AO = "psf minipsf psf1 minipsf1 psf2 minipsf2 ssf minissf dsf minidsf qsf miniqsf spu".split()
SID = "sid psid rsid".split()
CONSOLE = "usf miniusf gsf minigsf 2sf mini2sf sgc wsr gba agb sdat nds".split()
MOD = ("mod xm s3m it mtm 669 med mmd0 mmd1 mmd2 mmd3 okt stm far ult ptm dbm amf mdl digi psm j2b gdm imf dsm stx "
       "liq masi mgt rtm emod fnk ims xmf umx abk coco").split()
MIDI = "mid midi kar rmi smf mus xmi xmid hmp hmi mids".split()
TAB = "gp3 gp4 gp5 gpx gp musicxml mxl".split()
ADLIB = ("dro wlf adlib rad hsc hsp a2m a2t amd xms bam cmf adl d00 dfm ksm mad mdy ims mdi sci laa mkj cff dmo dtm "
         "mtk mtr rac raw sat sa2 xad bmf lds plx rol xsm pis msc rix mkf jbm got sop hsq sqx sdb agd ha2 fmk sng wm").split()
S98 = ['s98']
DISC = "cue chd gdi ccd".split()
PLAYLIST = "m3u m3u8 pls".split()
SKIP = set("txt zip 7z rar rsn jpg png nfo pdf exe dll jpeg gif bmp webp".split())
VGM = [l.strip() for l in open(HERE + '/vgmstream-extensions.txt') if re.fullmatch(r'[a-z0-9_+-]+', l.strip())]

GROUPS = [
 ('gme', 'Game Music Emu', '#ff5a5f', GME),
 ('common', 'Common audio', '#ff7ac8', COMMON),
 ('ao', 'PlayStation / Saturn / Dreamcast / QSound', '#b48aff', AO),
 ('sid', 'Commodore 64', '#6c7bff', SID),
 ('console', 'Console rips (N64, GBA, DS, SMS/GG, WonderSwan)', '#ff8a4c', CONSOLE),
 ('module', 'Tracker modules', '#4ade80', MOD),
 ('midi', 'MIDI and MIDI-based', '#ffb454', MIDI),
 ('tab', 'Tablature', '#e6d84e', TAB),
 ('s98', 'PC-98 / PC-88 register logs', '#c9e65a', S98),
 ('adlib', 'AdLib / OPL', '#2dd4bf', ADLIB),
 ('disc', 'CD image sheets', '#98a0c8', DISC),
 ('playlist', 'Playlists', '#c8b0ff', PLAYLIST),
 ('vgmstream', 'Game audio (vgmstream)', '#38c8f0', VGM),
]
seen = {}; rows = []
for key, label, col, exts in GROUPS:
    for e in exts:
        if e in seen or e in SKIP: continue
        seen[e] = key; rows.append((e, key, label, col))

# ---- icon ----
PAPER = 'M8 4H42L56 18V76H8Z'
PAPER_FILL, PAPER_STROKE, FOLD_FILL = '#0b0c13', '#2f3358', '#191c2e'
def wave(ext, col):
    # one bar per slot, heights drawn from the extension so each file type has its own shape
    h = 0
    for ch in ext: h = (h * 31 + ord(ch)) & 0xffffffff
    bars = ''
    for i in range(9):
        h = (h * 1664525 + 1013904223) & 0xffffffff
        ht = 5 + (h / 4294967296) * 22
        bars += f'<rect x="{13 + i * 4.4:g}" y="{40 - ht / 2:.2f}" width="3" height="{ht:.2f}" rx="1.5" fill="{col}"/>'
    return bars
def icon(ext, col):
    ext_u = ext.upper(); n = len(ext_u); size = min(11, 44 / (0.6 * n))
    base = 65 + 0.36 * size  # cap-height centred on y=65
    return ('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 80" width="64" height="80">'
            f'<title>{ext_u}</title>'
            f'<path d="{PAPER}" fill="{PAPER_FILL}" stroke="{PAPER_STROKE}" stroke-width="1.2" stroke-linejoin="round"/>'
            f'<path d="M42 4V18H56Z" fill="{FOLD_FILL}" stroke="{PAPER_STROKE}" stroke-width="1.2" stroke-linejoin="round"/>'
            f'{wave(ext, col)}<path d="{text_path(ext_u, size, 32, base)}" fill="#d8dbf5"/></svg>')

def ico(svg):
    """A multi-size .ico (PNG-compressed entries). The 64x80 page is centred on a square canvas."""
    sq = svg.replace('viewBox="0 0 64 80"', 'viewBox="-8 0 80 80"').replace('width="64" height="80"', 'width="80" height="80"')
    sizes = [16, 32, 48, 256]
    pngs = [cairosvg.svg2png(bytestring=sq.encode(), output_width=z, output_height=z) for z in sizes]
    out = struct.pack('<HHH', 0, 1, len(sizes)); off = 6 + 16 * len(sizes)
    for z, d in zip(sizes, pngs):
        out += struct.pack('<BBBBHHII', z % 256, z % 256, 0, 0, 1, 32, len(d), off); off += len(d)
    return out + b''.join(pngs)

# ---- mime ----
# Linux file types. system-mime.tsv (from snapshot-system-mime.py) lists what the desktop's own
# shared-mime-info packages already define, and every extension is sorted against it:
#  - the system has an audio type for it (FLAC, MP3, tracker modules, MIDI...): Chippy reuses that
#    type as it is, adding no glob, only its own icon and an entry in the desktop file;
#  - the system has a non-audio type for it (*.svg images, *.sig signatures, ROMs, source code...):
#    Chippy leaves it alone, unless the extension is in CHIPTUNE_FIRST;
#  - nobody claims it: Chippy defines its own audio/x-<ext> type.
# Icon names start with "chippy-": KDE's icon loader turns an icon it can't find in the current
# theme into "audio-x-generic" before looking in hicolor, so audio-* names lose to Breeze's
# generic icon. A name like chippy-audio-x-vgm never shortens to a generic one, so hicolor wins
# under any icon theme.
SYS_GLOBS, SYS_ALIAS, SYS_TYPES = {}, {}, {}   # SYS_TYPES: type -> English description
for l in open(HERE + '/system-mime.tsv'):
    p = l.rstrip('\n').split('\t')
    if p[0] == 'glob': SYS_GLOBS.setdefault(p[1], []).append(p[2])
    elif p[0] == 'alias': SYS_ALIAS[p[1]] = p[2]
    elif p[0] == 'type': SYS_TYPES[p[1]] = p[2] if len(p) > 2 else ''
# Chiptune extensions Chippy keeps although the system has a (rarely seen) non-audio type for them:
# SNES SPC vs PKCS#7 .spc, Atari SAP vs Thomson SAP disk images, GBA GSF vs Type 1 .gsf fonts
CHIPTUNE_FIRST = {'spc', 'sap', 'gsf'}
# System types that are audio despite their name
AUDIO_LIKE = {'application/x-shorten', 'application/ogg'}
# System audio types an extension of Chippy's shares only by name: Audible books (*.aax), AMR-WB
# speech (*.awb) and Windows Media playlists (*.wax, *.wvx) are not the game audio vgmstream reads
NOT_OURS = {'audio/vnd.audible.aax', 'audio/AMR-WB', 'audio/x-ms-asx'}
NO_GLOB = {'bin', 'dat', 'mov', 'sng', 'wm', 'gp', 'mus', 'ims', 'mad'}  # too generic, or claimed by other software
# Windows: extensions left to other software (or too generic) to register Chippy as their file type
WIN_SKIP = {'bin', 'dat', 'mov', 'mp4', 'webm', '3gp', '3g2', 'asf', 'cue', 'raw', 'rm', 'sng', 'wm', 'au', 'ra', 'gp', 'it', 'mus', 'ims', 'mad'}

def audio(t): return (t.startswith('audio/') or t in AUDIO_LIKE) and t not in NOT_OURS
def canon(t): return SYS_ALIAS.get(t, t)
def own_mime(e): return canon('audio/x-' + re.sub(r'[^a-z0-9]+', '', e.replace('+', 'plus')))
def icon_name(m): return 'chippy-' + m.replace('/', '-').replace('+', 'plus').replace('.', '-').lower()
def fname(e): return e.replace('+', 'plus')
def kind(e):
    """(mime types, glob?) for an extension: the system's audio types (no glob of Chippy's), or
    Chippy's own type with a glob, or nothing when the extension belongs to something else."""
    sys_types = SYS_GLOBS.get(e, [])
    shared = [t for t in sys_types if audio(t)]
    if shared: return shared, False
    if sys_types and e not in CHIPTUNE_FIRST: return [], False
    if e in NO_GLOB: return [], False
    return [own_mime(e)], True

TABBY = set(TAB)   # Tabby owns these types on Linux: Chippy defines no types or icons for them and doesn't list them
SYSTEM_OWNED = TABBY | set(PLAYLIST)   # likewise the system's playlist types: no mime types or icons of Chippy's
types = {}   # mime -> {'exts': [...], 'globs': [...], 'label': ..., 'own': bool, 'icon_ext': ext}
csvrows = []
for e, key, label, col in rows:
    svgpath = f'{ICONS}/svg/{fname(e)}.svg'
    if RENDER:
        svg = icon(e, col)
        open(svgpath, 'w').write(svg)
        if PNG: cairosvg.svg2png(bytestring=svg.encode(), write_to=f'{PNG}/{fname(e)}.png', output_width=256, output_height=320)
        open(f'{ICONS}/ico/{fname(e)}.ico', 'wb').write(ico(svg))
    mimes, glob = ([], False) if e in SYSTEM_OWNED else kind(e)
    for m in mimes:
        t = types.setdefault(m, {'exts': [], 'globs': [], 'label': label, 'own': m not in SYS_TYPES, 'icon_ext': e})
        t['exts'].append(e)
        if glob: t['globs'].append(e)
    csvrows.append((e, label, col, ' '.join(mimes), ' '.join(icon_name(m) for m in mimes),
                    'yes' if glob else 'system' if mimes else 'no', f'{fname(e)}.svg'))
xml = ['<?xml version="1.0" encoding="UTF-8"?>',
       '<mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info">']
for m, t in types.items():
    shutil.copyfile(f'{ICONS}/svg/{fname(t["icon_ext"])}.svg', f'{MIMEICONS}/{icon_name(m)}.svg')
    xml.append(f'  <mime-type type="{m}">')
    if t['own']:
        exts = t['exts']
        title = ' / '.join(x.upper() for x in exts[:3]) + ' audio'
        xml.append(f'    <comment>{t["label"]}: {title}</comment>')
        xml.append('    <generic-icon name="audio-x-generic"/>')
    else:
        # A system type: Chippy only gives it its icon. Qt and GLib read a type's description from
        # the first folder that defines the type, and Chippy's comes first, so repeat the system's
        # own (English) description or the file manager would show none
        xml.append(f'    <comment>{escape(SYS_TYPES[m]) or m}</comment>')
    xml.append(f'    <icon name="{icon_name(m)}"/>')
    for e in t['globs']:
        # weight 60 beats the system's 50 where a chiptune extension also means something else
        xml.append(f'    <glob pattern="*.{e}"' + (' weight="60"' if e in CHIPTUNE_FIRST else '') + '/>')
    xml.append('  </mime-type>')
xml.append('</mime-info>')
open(f'{LINUX}/chippy-music.xml', 'w').write('\n'.join(xml) + '\n')
with open(f'{ICONS}/index.csv', 'w', newline='') as f:
    w = csv.writer(f); w.writerow(['extension', 'group', 'colour', 'mime', 'linux_icon_name', 'mime_glob', 'file']); w.writerows(csvrows)
# The desktop entry lists every type Chippy opens: its own, the system's audio types it reuses,
# the playlist and other system types below, and all their aliases (KDE's "Music player" default
# app setting and older desktops ask by the old names: audio/x-flac, audio/x-wav, audio/vorbis...)
SYSTEM_TYPES = {'audio/basic', 'audio/vnd.rn-realaudio', 'application/vnd.rn-realmedia', 'audio/x-speex+ogg',
                'audio/x-mpegurl', 'audio/x-scpls', 'application/vnd.apple.mpegurl'}
listed = set(types) | SYSTEM_TYPES
listed |= {a for a, t in SYS_ALIAS.items() if t in listed}
dp = f'{LINUX}/chippy.desktop'   # keep the desktop entry's MimeType in step
lines = open(dp).read().splitlines()
for i, l in enumerate(lines):
    if l.startswith('MimeType='):
        lines[i] = 'MimeType=' + ';'.join(sorted({'application/zip', 'application/x-7z-compressed'} | listed)) + ';'
open(dp, 'w').write('\n'.join(lines) + '\n')
own = sum(t['own'] for t in types.values())
print(len(rows), 'extensions', own, 'mime types of its own', len(types) - own, 'system types with its icon', len(listed), 'listed')

# ---- Windows: one ProgId per extension, each with its own icon (included by chippy.iss) ----
BS = chr(92)
win = ['; Generated by packaging/file-icons/make.py: one file type per extension, with its icon.',
       '[Files]', 'Source: "..' + BS + '..' + BS + 'assets' + BS + 'file-icons' + BS + 'ico' + BS + '*.ico"; DestDir: "{app}' + BS + 'icons"; Flags: ignoreversion; Tasks: openwith', '', '[Registry]']
for e, key, label, col in rows:
    if e in WIN_SKIP: continue
    pid = f'Chippy.{e}'; k = 'Software' + BS + 'Classes' + BS + pid
    win += [f'Root: HKA; Subkey: "{k}"; ValueType: string; ValueName: ""; ValueData: "{e.upper()} music"; Flags: uninsdeletekey; Tasks: openwith',
            f'Root: HKA; Subkey: "{k}{BS}DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{{app}}{BS}icons{BS}{fname(e)}.ico"; Tasks: openwith',
            f'Root: HKA; Subkey: "{k}{BS}shell{BS}open{BS}command"; ValueType: string; ValueName: ""; ValueData: """{{app}}{BS}{{#AppExe}}"" ""%1"""; Tasks: openwith',
            f'Root: HKA; Subkey: "Software{BS}Classes{BS}.{e}{BS}OpenWithProgids"; ValueType: string; ValueName: "{pid}"; ValueData: ""; Flags: uninsdeletevalue; Tasks: openwith',
            f'Root: HKA; Subkey: "Software{BS}Classes{BS}Applications{BS}{{#AppExe}}{BS}SupportedTypes"; ValueType: string; ValueName: ".{e}"; ValueData: ""']
open(ROOT + '/packaging/windows/filetypes.iss', 'w', newline='\r\n').write('\n'.join(win) + '\n')
