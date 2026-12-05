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
TAB = "gp3 gp4 gp5 gpx gp musicxml mxl ptb gtp tef".split()
ADLIB = ("dro wlf adlib rad hsc hsp a2m a2t amd xms bam cmf adl d00 dfm ksm mad mdy ims mdi sci laa mkj cff dmo dtm "
         "mtk mtr rac raw sat sa2 xad bmf lds plx rol xsm pis msc rix mkf jbm got sop hsq sqx sdb agd ha2 fmk sng wm").split()
S98 = ['s98']
DISC = "cue chd gdi ccd".split()
PLAYLIST = "m3u m3u8 pls xspf wpl".split()
SKIP = set("txt zip 7z rar rsn jpg png nfo pdf exe dll jpeg gif bmp webp".split())
VGM = [l.strip() for l in open(HERE + '/vgmstream-extensions.txt') if re.fullmatch(r'[a-z0-9_+-]+', l.strip())]

# Families: formats that share one icon, one Linux mime type of Chippy's and one Windows file type,
# instead of one per extension. None: each extension keeps its own icon (the well-known formats).
FAMILIES = {
 # key: (icon label, description, Windows ProgId)
 'game': ('VGM', 'Video game music', 'Chippy.GameMusic'),
 'sid': ('SID', 'Commodore 64 music', 'Chippy.C64Music'),
 'module': ('MOD', 'Tracker module', 'Chippy.TrackerModule'),
 'midi': ('MIDI', 'MIDI music', 'Chippy.MidiMusic'),
 'adlib': ('ADLIB', 'AdLib music', 'Chippy.AdLibMusic'),
 'tab': ('TAB', 'Tablature', 'Chippy.Tablature'),
 'disc': ('CD', 'CD image', 'Chippy.DiscImage'),
}
GROUPS = [
 # (extensions, family or None)
 (GME, 'game'),
 (COMMON, None),
 (AO, 'game'),
 (SID, 'sid'),
 (CONSOLE, 'game'),
 (MOD, 'module'),
 (MIDI, 'midi'),
 (TAB, 'tab'),
 (S98, 'game'),
 (ADLIB, 'adlib'),
 (DISC, 'disc'),
 (PLAYLIST, None),
 (VGM, 'game'),
]
seen = set(); rows = []   # (extension, family, icon id)
for exts, fam in GROUPS:
    for e in exts:
        if e in seen or e in SKIP: continue
        seen.add(e); rows.append((e, fam, 'family-' + fam if fam else e.replace('+', 'plus')))
# Every icon has a waveform colour of its own. Codecs are cool (blues, cyans, greens, violets),
# the chip and retro families warm (reds, oranges, pinks); formats that belong together share a
# band of hues, and no two icons are closer than 0.03 in OKLab, so each stays distinguishable.
COLOURS = {
 # MPEG audio
 'mp3': '#62d1fe', 'mp2': '#43c4fd', 'mp1': '#40b2f2', 'mpga': '#47a0e2',
 # Musepack
 'mpc': '#88cdff', 'mpp': '#68b3fe', 'mpplus': '#6698e7',
 # AAC / MP4
 'aac': '#37dedf', 'm4a': '#42e0ff', 'm4b': '#04c8ee', 'm4r': '#0db6e1', 'f4a': '#0ca6d0',
 # Ogg / Xiph
 'ogg': '#77dda1', 'oga': '#5dd39c', 'ogx': '#3cc998', 'opus': '#25be95', 'spx': '#0eb192',
 # WebM / Matroska
 'weba': '#5adfb9', 'mka': '#03afa7',
 # lossless
 'flac': '#a1e593', 'alac': '#95d986', 'ape': '#88ce79', 'wv': '#7cc36c', 'tta': '#72b763',
 'tak': '#69ac5a', 'shn': '#60a052',
 # PCM / uncompressed
 'wav': '#6de7ff', 'wave': '#42e9f3', 'w64': '#24d5f1', 'aif': '#0fcbd9', 'aiff': '#0cbfd5',
 'aifc': '#0bb6c1', 'caf': '#0eabbc', 'au': '#09a1b1', 'voc': '#0695a8',
 # DSD
 'dff': '#87acfe',
 # surround
 'ac3': '#acb9ff', 'dts': '#968ae3',
 # proprietary / speech
 'wma': '#c0c4ff', 'ra': '#b7a6fe', 'rm': '#b193f1', 'amr': '#aa83d9',
 # playlists
 'm3u': '#d0b4fe', 'm3u8': '#cea2fe', 'pls': '#c994f0', 'xspf': '#c288dd', 'wpl': '#ba7dcb',
 # chip and retro families
 'family-game': '#f67f78', 'family-sid': '#ff97b3', 'family-module': '#ed8c42',
 'family-midi': '#eea836', 'family-adlib': '#f4845d', 'family-disc': '#ff8aa4', 'family-tab': '#e6d84e',
}
ICONS_TO_DRAW = {}   # icon id -> (label, colour, glyph); the colour is looked up when an icon is drawn
for e, fam, iid in rows:
    if fam: ICONS_TO_DRAW[iid] = (FAMILIES[fam][0], COLOURS.get(iid), 'wave')
    else: ICONS_TO_DRAW[iid] = (e.upper(), COLOURS.get(iid), 'list' if e in PLAYLIST else 'wave')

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
def playlist_lines(col):
    # a list: a play mark and four lines of different lengths
    out = f'<path d="M13 26.5L19 30L13 33.5Z" fill="{col}"/>'
    for i, w in enumerate((31, 24, 28, 19)):
        y = 28.5 + i * 7.5
        out += f'<rect x="{13 if i else 22}" y="{y:g}" width="{w - (9 if not i else 0)}" height="3" rx="1.5" fill="{col}"' + ('' if i == 0 else ' opacity="0.75"') + '/>'
    return out
def icon(label, col, glyph='wave'):
    ext_u = label; n = len(ext_u); size = min(11, 44 / (0.6 * n))
    base = 65 + 0.36 * size  # cap-height centred on y=65
    return ('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 80" width="64" height="80">'
            f'<title>{ext_u}</title>'
            f'<path d="{PAPER}" fill="{PAPER_FILL}" stroke="{PAPER_STROKE}" stroke-width="1.2" stroke-linejoin="round"/>'
            f'<path d="M42 4V18H56Z" fill="{FOLD_FILL}" stroke="{PAPER_STROKE}" stroke-width="1.2" stroke-linejoin="round"/>'
            f'{playlist_lines(col) if glyph == "list" else wave(label.lower(), col)}<path d="{text_path(ext_u, size, 32, base)}" fill="#d8dbf5"/></svg>')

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
#    Chippy leaves it alone, unless the extension is in OURS_FIRST;
#  - nobody claims it: Chippy's own type, one per family (audio/x-chippy-game for every video game
#    format...), or audio/x-<ext> for the few common formats the system lacks.
# Playlists are the system's types, given Chippy's icons.
# Icon names start with "chippy-": KDE's icon loader turns an icon it can't find in the current
# theme into "audio-x-generic" before looking in hicolor, so audio-* names lose to Breeze's
# generic icon. A name like chippy-game never shortens to a generic one, so hicolor wins
# under any icon theme.
SYS_GLOBS, SYS_ALIAS, SYS_TYPES = {}, {}, {}   # SYS_TYPES: type -> English description
for l in open(HERE + '/system-mime.tsv'):
    p = l.rstrip('\n').split('\t')
    if p[0] == 'glob': SYS_GLOBS.setdefault(p[1], []).append(p[2])
    elif p[0] == 'alias': SYS_ALIAS[p[1]] = p[2]
    elif p[0] == 'type': SYS_TYPES[p[1]] = p[2] if len(p) > 2 else ''
# Music extensions Chippy keeps although the system has a (rarely seen) non-audio type for them, with
# a glob of weight 60 that beats the system's 50: SNES SPC vs PKCS#7 .spc, Atari SAP vs Thomson SAP
# disk images, GBA GSF vs Type 1 .gsf fonts, DSMI/Asylum AMF modules vs Flash's Action Message
# Format, Standard MIDI Files vs StarOffice formulas
OURS_FIRST = {'spc', 'sap', 'gsf', 'amf', 'smf'}
# Extensions shared with a common system type, Chippy's only where the file's first bytes say so:
# XMIDI (IFF "FORM" ... "XDIR") vs UML's XML Metadata Interchange
MAGIC = {'xmi': [('FORM', 0), ('XDIR', 8)]}
# System types that are audio despite their name
AUDIO_LIKE = {'application/x-shorten', 'application/ogg'}
# System audio types an extension of Chippy's shares only by name: Audible books (*.aax), AMR-WB
# speech (*.awb) and Windows Media playlists (*.wax, *.wvx) are not the game audio vgmstream reads
NOT_OURS = {'audio/vnd.audible.aax', 'audio/AMR-WB', 'audio/x-ms-asx'}
# Too generic, or used by other software for files that aren't music
NO_GLOB = {'bin', 'dat', 'mov', 'sng', 'wm', 'gp', 'mad'}
# System types that aren't audio but that Chippy opens (listed in the desktop entry, and registered
# on Windows, without icons of Chippy's): RealMedia, and CD images and cue sheets, whose audio
# tracks it plays
SYSTEM_EXTRA = {'rm': 'application/vnd.rn-realmedia', 'cue': 'application/x-cue',
                'gdi': 'application/x-gd-rom-cue', 'chd': 'application/x-mame-chd'}

def audio(t): return (t.startswith('audio/') or t in AUDIO_LIKE) and t not in NOT_OURS
def canon(t): return SYS_ALIAS.get(t, t)
def own_mime(e, fam): return canon('audio/x-chippy-' + fam if fam else 'audio/x-' + re.sub(r'[^a-z0-9]+', '', e.replace('+', 'plus')))
def kind(e, fam):
    """(mime types, glob?) for an extension: the system's audio types (no glob of Chippy's), or
    Chippy's own type with a glob, or nothing when the extension belongs to something else."""
    sys_types = SYS_GLOBS.get(e, [])
    if e in PLAYLIST: return sys_types, False
    shared = [t for t in sys_types if audio(t)]
    if shared: return shared, False
    if sys_types and e not in OURS_FIRST and e not in MAGIC: return [], False
    if e in NO_GLOB: return [], False
    return [own_mime(e, fam)], True

TABBY = set(TAB)   # Tabby owns these types, on Linux and Windows: Chippy defines no types or icons for them and doesn't list them
types = {}   # mime -> {'globs': [...], 'own': bool, 'icon': icon id, 'comment': ...}
csvrows = []; drawn = set()
def render(iid):
    if iid in drawn or not RENDER: return
    drawn.add(iid)
    label, col, glyph = ICONS_TO_DRAW[iid]
    if not col: sys.exit(f"{iid}: no colour in COLOURS")
    svg = icon(label, col, glyph)
    open(f'{ICONS}/svg/{iid}.svg', 'w').write(svg)
    if PNG: cairosvg.svg2png(bytestring=svg.encode(), write_to=f'{PNG}/{iid}.png', output_width=256, output_height=320)
    open(f'{ICONS}/ico/{iid}.ico', 'wb').write(ico(svg))
def icon_name(iid): return 'chippy-' + iid.replace('family-', '')
for e, fam, iid in rows:
    mimes, glob = ([], False) if e in TABBY else kind(e, fam)
    for m in mimes:
        own = m not in SYS_TYPES
        comment = (FAMILIES[fam][1] if fam else e.upper() + ' audio') if own else SYS_TYPES[m] or m
        t = types.setdefault(m, {'globs': [], 'own': own, 'icon': iid, 'comment': comment})
        if glob: t['globs'].append(e)
    csvrows.append((e, FAMILIES[fam][1] if fam else 'Playlist' if e in PLAYLIST else 'Common audio',
                    ' '.join(mimes), ' '.join(icon_name(types[m]['icon']) for m in mimes),
                    'yes' if glob else 'system' if mimes else 'no', f'{iid}.svg'))
xml = ['<?xml version="1.0" encoding="UTF-8"?>',
       '<mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info">']
for m, t in types.items():
    render(t['icon'])
    shutil.copyfile(f'{ICONS}/svg/{t["icon"]}.svg', f'{MIMEICONS}/{icon_name(t["icon"])}.svg')
    xml.append(f'  <mime-type type="{m}">')
    # A system type: Chippy only gives it its icon. Qt and GLib read a type's description from the
    # first folder that defines the type, and Chippy's comes first, so it repeats the system's own
    # (English) description or the file manager would show none
    xml.append(f'    <comment>{escape(t["comment"])}</comment>')
    if t['own']: xml.append('    <generic-icon name="audio-x-generic"/>')
    xml.append(f'    <icon name="{icon_name(t["icon"])}"/>')
    for e in t['globs']:
        xml.append(f'    <glob pattern="*.{e}"' + (' weight="60"' if e in OURS_FIRST else '') + '/>')
    magic = [(e, MAGIC[e]) for e in t['globs'] if e in MAGIC]
    if magic:
        # with two types' globs matching a file, its first bytes choose
        xml.append('    <magic priority="50">')
        for e, ms in magic:
            first, rest = ms[0], ms[1:]
            inner = ''.join(f'<match type="string" value="{v}" offset="{o}"/>' for v, o in rest)
            xml.append(f'      <match type="string" value="{first[0]}" offset="{first[1]}">{inner}</match>')
        xml.append('    </magic>')
    xml.append('  </mime-type>')
xml.append('</mime-info>')
open(f'{LINUX}/chippy-music.xml', 'w').write('\n'.join(xml) + '\n')
with open(f'{ICONS}/index.csv', 'w', newline='') as f:
    w = csv.writer(f); w.writerow(['extension', 'kind', 'mime', 'linux_icon_name', 'mime_glob', 'file']); w.writerows(csvrows)
# The desktop entry lists every type Chippy opens: its own, the system's audio and playlist types it
# gives its icons, the others above, and all their aliases (KDE's "Music player" default app
# setting and older desktops ask by the old names: audio/x-flac, audio/x-wav, audio/vorbis...)
SYSTEM_TYPES = {'audio/basic', 'audio/vnd.rn-realaudio', 'audio/x-speex+ogg'} | set(SYSTEM_EXTRA.values())
listed = set(types) | SYSTEM_TYPES
listed |= {a for a, t in SYS_ALIAS.items() if t in listed}
dp = f'{LINUX}/chippy.desktop'   # keep the desktop entry's MimeType in step
lines = open(dp).read().splitlines()
for i, l in enumerate(lines):
    if l.startswith('MimeType='):
        lines[i] = 'MimeType=' + ';'.join(sorted({'application/zip', 'application/x-7z-compressed'} | listed)) + ';'
open(dp, 'w').write('\n'.join(lines) + '\n')
own = sum(t['own'] for t in types.values())
print(len(rows), 'extensions', len(ICONS_TO_DRAW), 'icons', own, 'mime types of its own', len(types) - own,
      'system types with its icon', len(listed), 'listed')

# ---- Windows: one file type (ProgId) per family, and one per common format and playlist ----
# An extension is registered where Linux gives it a type (so not *.svg, *.sig, ROMs, videos...),
# and for SYSTEM_EXTRA; never for the tab formats, which belong to Tabby (on Windows too). Registering only adds Chippy
# under "Open with": it never takes an extension over.
BS = chr(92)
def win_ok(e, fam):
    if e in NO_GLOB or e in TABBY: return False
    return e in SYSTEM_EXTRA or bool(kind(e, fam)[0])
def progid(e, fam): return FAMILIES[fam][2] if fam else f'Chippy.{e}'
win = ['; Generated by packaging/file-icons/make.py: one file type per family of formats (and per common',
       '; format and playlist), with its icon, offered under "Open with" for each extension.',
       '[InstallDelete]', '; the icons of older versions (one per extension)',
       'Type: files; Name: "{app}' + BS + 'icons' + BS + '*.ico"', '',
       '[Files]', 'Source: "..' + BS + '..' + BS + 'assets' + BS + 'file-icons' + BS + 'ico' + BS + '*.ico"; DestDir: "{app}' + BS + 'icons"; Flags: ignoreversion; Tasks: openwith', '', '[Registry]']
done = set()
for e, fam, iid in rows:
    if fam or not win_ok(e, fam):
        # older versions had a file type of its own for every extension: take it away
        win += [f'Root: HKA; Subkey: "Software{BS}Classes{BS}Chippy.{e}"; ValueType: none; Flags: deletekey dontcreatekey',
                f'Root: HKA; Subkey: "Software{BS}Classes{BS}.{e}{BS}OpenWithProgids"; ValueType: none; ValueName: "Chippy.{e}"; Flags: deletevalue dontcreatekey',
                f'Root: HKA; Subkey: "Software{BS}Classes{BS}Applications{BS}{{#AppExe}}{BS}SupportedTypes"; ValueType: none; ValueName: ".{e}"; Flags: deletevalue dontcreatekey']
    if not win_ok(e, fam): continue
    pid = progid(e, fam); k = 'Software' + BS + 'Classes' + BS + pid
    if pid not in done:
        done.add(pid); render(iid)
        desc = FAMILIES[fam][1] if fam else ('{} playlist' if e in PLAYLIST else '{} audio').format(e.upper())
        win += [f'Root: HKA; Subkey: "{k}"; ValueType: string; ValueName: ""; ValueData: "{desc}"; Flags: uninsdeletekey; Tasks: openwith',
                f'Root: HKA; Subkey: "{k}{BS}DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{{app}}{BS}icons{BS}{iid}.ico"; Tasks: openwith',
                f'Root: HKA; Subkey: "{k}{BS}shell{BS}open{BS}command"; ValueType: string; ValueName: ""; ValueData: """{{app}}{BS}{{#AppExe}}"" ""%1"""; Tasks: openwith']
    win += [f'Root: HKA; Subkey: "Software{BS}Classes{BS}.{e}{BS}OpenWithProgids"; ValueType: string; ValueName: "{pid}"; ValueData: ""; Flags: uninsdeletevalue; Tasks: openwith',
            f'Root: HKA; Subkey: "Software{BS}Classes{BS}Applications{BS}{{#AppExe}}{BS}SupportedTypes"; ValueType: string; ValueName: ".{e}"; ValueData: ""']
open(ROOT + '/packaging/windows/filetypes.iss', 'w', newline='\r\n').write('\n'.join(win) + '\n')
print(len(done), 'Windows file types for', sum(win_ok(e, f) for e, f, _ in rows), 'extensions')
