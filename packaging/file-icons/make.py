import os, re, shutil, csv, sys
from fontTools.ttLib import TTFont
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
import cairosvg, struct

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
ICONS = ROOT + '/assets/file-icons'
LINUX = ROOT + '/packaging/linux'
MIMEICONS = LINUX + '/icons/hicolor/scalable/mimetypes'
PNG = sys.argv[1] if len(sys.argv) > 1 else None   # optional: also write 256px PNGs here
for d in [ICONS + '/svg', ICONS + '/ico', MIMEICONS]:
    shutil.rmtree(d, ignore_errors=True); os.makedirs(d)
if PNG: os.makedirs(PNG, exist_ok=True)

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
KNOWN = {'nsf':'audio/x-nsf','nsfe':'audio/x-nsfe','spc':'audio/x-spc','gbs':'audio/x-gbs','vgm':'audio/x-vgm','vgz':'audio/x-vgz',
 'sap':'audio/x-sap','sid':'audio/prs.sid','mod':'audio/x-mod','xm':'audio/x-xm','s3m':'audio/x-s3m','it':'audio/x-it',
 'mid':'audio/midi','midi':'audio/midi','mp3':'audio/mpeg','mpga':'audio/mpeg','flac':'audio/flac','wav':'audio/x-wav','wave':'audio/x-wav',
 'ogg':'audio/ogg','oga':'audio/ogg','m4a':'audio/mp4','aac':'audio/aac','aif':'audio/x-aiff','aiff':'audio/x-aiff','opus':'audio/x-opus+ogg',
 'wma':'audio/x-ms-wma','ac3':'audio/ac3','ape':'audio/x-ape','wv':'audio/x-wavpack','mpc':'audio/x-musepack','mp+':'audio/x-musepack',
 'mpp':'audio/x-musepack','tta':'audio/x-tta','au':'audio/basic','voc':'audio/x-voc','caf':'audio/x-caf','mka':'audio/x-matroska',
 'webm':'audio/webm','rm':'audio/x-pn-realaudio','ra':'audio/vnd.rn-realaudio','mp2':'audio/mpeg','spx':'audio/x-speex',
 'm3u':'audio/x-mpegurl','m3u8':'audio/x-mpegurl','pls':'audio/x-scpls'}
NO_GLOB = {'bin', 'dat', 'mov', 'mp4', 'webm', '3gp', '3g2', 'asf', 'cue', 'raw', 'rm', 'sng', 'wm', 'au', 'ra', 'gp', 'it', 'mus', 'ims', 'mad'}  # claimed by other software or too generic
def mime_of(e):
    return KNOWN.get(e) or 'audio/x-' + re.sub(r'[^a-z0-9]+', '', e.replace('+', 'plus')) if e not in KNOWN else KNOWN[e]
def mime_name(e): return mime_of(e)
def icon_name(m): return m.replace('/', '-').replace('+', 'plus').replace('.', '-')
def fname(e): return e.replace('+', 'plus')

TABBY_TYPES = {'application/x-guitar-pro', 'application/x-guitar-pro-3', 'application/x-guitar-pro-4', 'application/x-guitar-pro-5', 'application/x-guitar-pro-6', 'application/x-guitar-pro-7', 'application/vnd.recordare.musicxml+xml', 'application/vnd.recordare.musicxml'}
TABBY = set(TAB)   # Tabby owns these types on Linux; Chippy only lists itself as able to open them
SYSTEM_OWNED = TABBY | set(PLAYLIST)   # likewise the system's playlist types: no mime types or icons of Chippy's
done_mime = {}; xml = ['<?xml version="1.0" encoding="UTF-8"?>',
 '<mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info">']
byMime = {}
for e, key, label, col in rows:
    if e not in SYSTEM_OWNED: byMime.setdefault(mime_of(e), []).append((e, label))
csvrows = []
for e, key, label, col in rows:
    svg = icon(e, col)
    open(f'{ICONS}/svg/{fname(e)}.svg', 'w').write(svg)
    if PNG: cairosvg.svg2png(bytestring=svg.encode(), write_to=f'{PNG}/{fname(e)}.png', output_width=256, output_height=320)
    open(f'{ICONS}/ico/{fname(e)}.ico', 'wb').write(ico(svg))
    m = mime_of(e)
    if m not in done_mime and e not in SYSTEM_OWNED:
        done_mime[m] = e
        open(f'{MIMEICONS}/{icon_name(m)}.svg', 'w').write(svg)
    csvrows.append((e, label, col, m, icon_name(m), 'no' if e in NO_GLOB else 'yes', f'{fname(e)}.svg'))
for m, items in byMime.items():
    exts = [e for e, _ in items]; first = exts[0]
    title = ' / '.join(x.upper() for x in exts[:3]) + ' audio' if len(exts) > 1 else first.upper() + ' audio'
    xml.append(f'  <mime-type type="{m}">')
    xml.append(f'    <comment>{items[0][1]}: {title}</comment>')
    xml.append(f'    <icon name="{icon_name(m)}"/>')
    for e in exts:
        if e not in NO_GLOB: xml.append(f'    <glob pattern="*.{e}" weight="60"/>')
    xml.append('  </mime-type>')
xml.append('</mime-info>')
open(f'{LINUX}/chippy-music.xml', 'w').write('\n'.join(xml) + '\n')
with open(f'{ICONS}/index.csv', 'w', newline='') as f:
    w = csv.writer(f); w.writerow(['extension', 'group', 'colour', 'mime', 'linux_icon_name', 'mime_glob', 'file']); w.writerows(csvrows)
globbed = sorted(m for m, it in byMime.items() if any(e not in NO_GLOB for e, _ in it))
# Types the system's shared-mime-info already defines for formats Chippy plays: no glob of Chippy's
# own (NO_GLOB), but the desktop entry still has to say Chippy opens them
SYSTEM_TYPES = {'audio/basic', 'audio/vnd.rn-realaudio', 'audio/x-pn-realaudio', 'audio/x-speex+ogg',
                # playlists (audio/mpegurl is an alias of audio/x-mpegurl, listed too for desktops that ask for it)
                'audio/x-mpegurl', 'audio/mpegurl', 'audio/x-scpls', 'application/vnd.apple.mpegurl'}
dp = f'{LINUX}/chippy.desktop'   # keep the desktop entry's MimeType in step
lines = open(dp).read().splitlines()
for i, l in enumerate(lines):
    if l.startswith('MimeType='):
        lines[i] = 'MimeType=' + ';'.join(sorted({'application/zip', 'application/x-7z-compressed'} | set(globbed) | SYSTEM_TYPES | TABBY_TYPES)) + ';'
open(dp, 'w').write('\n'.join(lines) + '\n')
print(len(rows), 'icons', len(done_mime), 'mime types')

# ---- Windows: one ProgId per extension, each with its own icon (included by chippy.iss) ----
BS = chr(92)
win = ['; Generated by packaging/file-icons/make.py: one file type per extension, with its icon.',
       '[Files]', 'Source: "..' + BS + '..' + BS + 'assets' + BS + 'file-icons' + BS + 'ico' + BS + '*.ico"; DestDir: "{app}' + BS + 'icons"; Flags: ignoreversion; Tasks: openwith', '', '[Registry]']
for e, key, label, col in rows:
    if e in NO_GLOB: continue
    pid = f'Chippy.{e}'; k = 'Software' + BS + 'Classes' + BS + pid
    win += [f'Root: HKA; Subkey: "{k}"; ValueType: string; ValueName: ""; ValueData: "{e.upper()} music"; Flags: uninsdeletekey; Tasks: openwith',
            f'Root: HKA; Subkey: "{k}{BS}DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{{app}}{BS}icons{BS}{fname(e)}.ico"; Tasks: openwith',
            f'Root: HKA; Subkey: "{k}{BS}shell{BS}open{BS}command"; ValueType: string; ValueName: ""; ValueData: """{{app}}{BS}{{#AppExe}}"" ""%1"""; Tasks: openwith',
            f'Root: HKA; Subkey: "Software{BS}Classes{BS}.{e}{BS}OpenWithProgids"; ValueType: string; ValueName: "{pid}"; ValueData: ""; Flags: uninsdeletevalue; Tasks: openwith',
            f'Root: HKA; Subkey: "Software{BS}Classes{BS}Applications{BS}{{#AppExe}}{BS}SupportedTypes"; ValueType: string; ValueName: ".{e}"; ValueData: ""']
open(ROOT + '/packaging/windows/filetypes.iss', 'w', newline='\r\n').write('\n'.join(win) + '\n')
