#!/usr/bin/env python3
"""Generates the Chippy icon concepts (dark themed). Run: python3 gen.py"""
import math, os, textwrap

# ---- palettes -------------------------------------------------------------
# bg_a outer, bg_b centre, ta/tb top-face gradient, sl/sr side faces, edge, acc bright, glow, pin
P = {
 'midnight': dict(bg_a='#080a16', bg_b='#161a3a', ta='#4a4fb0', tb='#6a3fb0', sl='#1e2156', sr='#2b1f5c', edge='#8c90ff', acc='#dffff8', glow='#7ff5e0', pin='#9aa3c7'),
 'synth':    dict(bg_a='#12041f', bg_b='#3a0f4f', ta='#7b2ff7', tb='#f107a3', sl='#3a0d5e', sr='#5b0b52', edge='#ff9de6', acc='#fff1fb', glow='#ff4fd8', pin='#ffc2f0'),
 'amber':    dict(bg_a='#0d0802', bg_b='#2a1805', ta='#7a4a10', tb='#b86a10', sl='#3a2208', sr='#4d2c08', edge='#ffc766', acc='#fff2d0', glow='#ffb03a', pin='#d9b36a'),
 'phosphor': dict(bg_a='#020a05', bg_b='#08301a', ta='#0e6b3a', tb='#13a05a', sl='#06331c', sr='#08452a', edge='#7dffb0', acc='#eafff1', glow='#39ff88', pin='#9fdcb4'),
 'ice':      dict(bg_a='#050a14', bg_b='#0c2340', ta='#1d6fb8', tb='#3ec3e8', sl='#0d3158', sr='#123f6b', edge='#a8e8ff', acc='#f2fcff', glow='#52d8ff', pin='#a9c8de'),
 'ember':    dict(bg_a='#0f0405', bg_b='#2d0b0e', ta='#a31621', tb='#e8531f', sl='#4a0b12', sr='#63100f', edge='#ffa27a', acc='#fff0e6', glow='#ff6a3a', pin='#e0a090'),
 'violet':   dict(bg_a='#07040f', bg_b='#1b0f3a', ta='#5b34c9', tb='#9a5bff', sl='#261266', sr='#321a80', edge='#c8b0ff', acc='#f6f0ff', glow='#b48cff', pin='#b9aee0'),
 'graphite': dict(bg_a='#08090b', bg_b='#1a1d22', ta='#3a4049', tb='#5a626e', sl='#1c2026', sr='#262b33', edge='#cfd6e0', acc='#ffffff', glow='#e8eef8', pin='#aeb6c2'),
 'gold':     dict(bg_a='#080705', bg_b='#1c170c', ta='#6b5316', tb='#c8a43a', sl='#2e240a', sr='#3d300b', edge='#ffe38a', acc='#fffbe8', glow='#ffd24a', pin='#e6d08a'),
 'gb':       dict(bg_a='#061006', bg_b='#0f2a10', ta='#306230', tb='#5a8f3c', sl='#16351a', sr='#1f4722', edge='#c5e87a', acc='#e6ffb0', glow='#9bbc0f', pin='#a9c97a'),
 'sunset':   dict(bg_a='#0c0612', bg_b='#2b0f36', ta='#d6336c', tb='#ff9a3c', sl='#5a1646', sr='#7a1f3e', edge='#ffd0a0', acc='#fff6e8', glow='#ffa04a', pin='#f0b8a0'),
 'mint':     dict(bg_a='#04100f', bg_b='#0a2e2a', ta='#14877a', tb='#4be0b4', sl='#0a3d3a', sr='#0f504a', edge='#b6fff0', acc='#f0fffb', glow='#5bffd5', pin='#a8d8cc'),
}

# ---- svg helpers ----------------------------------------------------------
class Icon:
    def __init__(s, name, pal):
        s.name, s.p, s.defs, s.body, s.n = name, P[pal], [], [], 0
    def uid(s, k='g'):
        s.n += 1; return f'i{s.name[:2]}{k}{s.n}'
    def grad(s, c1, c2, x1=0, y1=0, x2=1, y2=1):
        i = s.uid('l')
        s.defs.append(f'<linearGradient id="{i}" x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}"><stop offset="0" stop-color="{c1}"/><stop offset="1" stop-color="{c2}"/></linearGradient>')
        return f'url(#{i})'
    def radial(s, c1, c2, cx=.5, cy=.5, r=.7, op1=1, op2=1):
        i = s.uid('r')
        s.defs.append(f'<radialGradient id="{i}" cx="{cx}" cy="{cy}" r="{r}"><stop offset="0" stop-color="{c1}" stop-opacity="{op1}"/><stop offset="1" stop-color="{c2}" stop-opacity="{op2}"/></radialGradient>')
        return f'url(#{i})'
    def blur(s, sd=3):
        i = s.uid('f')
        s.defs.append(f'<filter id="{i}" x="-40%" y="-40%" width="180%" height="180%"><feGaussianBlur stdDeviation="{sd}"/></filter>')
        return f'url(#{i})'
    def add(s, x): s.body.append(x)
    def svg(s):
        return (f'<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 256 256">\n'
                f'<defs>{"".join(s.defs)}</defs>\n' + '\n'.join(s.body) + '\n</svg>\n')

def f(x): return f'{x:.1f}'.rstrip('0').rstrip('.')

# ---- backgrounds ----------------------------------------------------------
def background(ic, shape='squircle', deco=None):
    p = ic.p
    fill = ic.radial(p['bg_b'], p['bg_a'], .5, .42, .75)
    clip = ic.uid('c')
    if shape == 'circle': sh = '<circle cx="128" cy="128" r="124"%s/>'
    elif shape == 'square': sh = '<rect width="256" height="256"%s/>'
    elif shape == 'hex':
        pts = ' '.join(f'{f(128+124*math.cos(math.radians(60*i-90)))},{f(128+124*math.sin(math.radians(60*i-90)))}' for i in range(6))
        sh = f'<polygon points="{pts}"%s/>'
    else: sh = '<rect width="256" height="256" rx="56"%s/>'
    ic.defs.append(f'<clipPath id="{clip}">{sh % ""}</clipPath>')
    ic.add(sh % f' fill="{fill}"')
    ic.add(f'<g clip-path="url(#{clip})">')
    if deco == 'grid':
        for i in range(0, 257, 16):
            ic.add(f'<path d="M{i} 0V256M0 {i}H256" stroke="{p["edge"]}" stroke-width="0.6" opacity="0.07"/>')
    elif deco == 'scan':
        for y in range(0, 256, 4):
            ic.add(f'<rect y="{y}" width="256" height="1.4" fill="#000" opacity="0.28"/>')
    elif deco == 'rays':
        for i in range(16):
            a = math.radians(i*22.5)
            x, y = 128+200*math.cos(a), 128+200*math.sin(a)
            x2, y2 = 128+200*math.cos(a+.1), 128+200*math.sin(a+.1)
            ic.add(f'<path d="M128 128L{f(x)} {f(y)}L{f(x2)} {f(y2)}Z" fill="{p["glow"]}" opacity="0.05"/>')
    elif deco == 'dots':
        for x in range(12, 256, 24):
            for y in range(12, 256, 24):
                ic.add(f'<circle cx="{x}" cy="{y}" r="1.4" fill="{p["edge"]}" opacity="0.18"/>')
    elif deco == 'pcb':
        g = ic.blur(0.6)
        for pts in ([(0,60),(40,60),(60,80),(60,110)], [(256,70),(210,70),(190,50),(150,50)], [(0,200),(46,200),(70,176)], [(256,196),(200,196),(180,216),(180,256)], [(30,0),(30,24),(50,44)], [(226,256),(226,230),(206,210)]):
            d = 'M' + 'L'.join(f'{x} {y}' for x, y in pts)
            ic.add(f'<path d="{d}" stroke="{p["glow"]}" stroke-width="1.6" fill="none" opacity="0.22"/>')
            x, y = pts[-1]; ic.add(f'<circle cx="{x}" cy="{y}" r="3" fill="none" stroke="{p["glow"]}" stroke-width="1.4" opacity="0.3"/>')
    elif deco == 'stars':
        import random; r = random.Random(7)
        for _ in range(26):
            x, y, s = r.uniform(8, 248), r.uniform(8, 120), r.choice([1, 1, 1.6, 2.2])
            ic.add(f'<rect x="{f(x)}" y="{f(y)}" width="{s}" height="{s}" fill="{p["acc"]}" opacity="{r.uniform(.2,.7):.2f}"/>')
    elif deco == 'horizon':
        for i, y in enumerate(range(150, 256, 10)):
            ic.add(f'<path d="M0 {y}H256" stroke="{p["glow"]}" stroke-width="1" opacity="{0.05+0.025*i:.2f}"/>')
        for x in range(-200, 460, 40):
            ic.add(f'<path d="M128 140L{x} 256" stroke="{p["glow"]}" stroke-width="1" opacity="0.1"/>')
    return clip

def end_bg(ic): ic.add('</g>')

# ---- top-face motifs (drawn in a 100x100 surface box) ----------------------
def motif(ic, kind, c=None):
    p = ic.p; a, g = p['acc'], p['glow']
    gf = ic.blur(2.2)
    def stroke(d, w=4):
        return (f'<path d="{d}" stroke="{g}" stroke-width="{w*2.2}" fill="none" filter="{gf}" opacity="0.85" stroke-linejoin="round"/>'
                f'<path d="{d}" stroke="{a}" stroke-width="{w}" fill="none" stroke-linejoin="round" stroke-linecap="round"/>')
    def pix(rows, ox, oy, s):
        out = []
        for j, r in enumerate(rows):
            for i, ch in enumerate(r):
                if ch == '#': out.append(f'<rect x="{ox+i*s}" y="{oy+j*s}" width="{s+.3}" height="{s+.3}"/>')
        return f'<g fill="{g}" filter="{gf}" opacity="0.85">{"".join(out)}</g><g fill="{a}">{"".join(out)}</g>'
    if kind == 'square':
        return stroke('M8 64h16v-30h18v30h18v-30h18v30h14')
    if kind == 'sine':
        return stroke('M6 50C20 10 34 10 47 50S74 90 94 50', 4.5)
    if kind == 'saw':
        return stroke('M8 64L30 34V64L52 34V64L74 34V64L92 40', 4)
    if kind == 'tri':
        return stroke('M6 52L24 28L42 76L60 28L78 76L94 52', 4)
    if kind == 'bars':
        hs = [30, 52, 40, 70, 56, 82, 46]
        bars = ''.join(f'<rect x="{10+i*12.4}" y="{90-h}" width="8" height="{h}" rx="1"/>' for i, h in enumerate(hs))
        return f'<g fill="{g}" filter="{gf}" opacity="0.8">{bars}</g><g fill="{a}">{bars}</g>'
    if kind == 'wave':
        hs = [8, 16, 30, 46, 62, 40, 24, 54, 70, 44, 28, 16, 8]
        l = ''.join(f'<rect x="{9+i*6.6}" y="{50-h/2}" width="3.6" height="{h}" rx="1.8"/>' for i, h in enumerate(hs))
        return f'<g fill="{g}" filter="{gf}" opacity="0.8">{l}</g><g fill="{a}">{l}</g>'
    if kind == 'heart':
        return pix(['.##.##.', '#######', '#######', '.#####.', '..###..', '...#...'], 15, 18, 10)
    if kind == 'note':
        return pix(['....####', '....#..#', '....#..#', '....#..#', '....#..#', '.####.##', '#####.##', '.###....'], 14, 14, 9.5)
    if kind == 'invader':
        return pix(['..#.....#..', '...#...#...', '..#######..', '.##.###.##.', '###########', '#.#######.#', '#.#.....#.#', '...##.##...'], 11, 18, 7.4)
    if kind == 'play':
        return stroke('M34 22L74 50L34 78Z', 5)
    if kind == 'die':
        return (f'<rect x="14" y="14" width="72" height="72" fill="none" stroke="{g}" stroke-width="8" filter="{gf}" opacity="0.8"/>'
                f'<rect x="14" y="14" width="72" height="72" fill="none" stroke="{a}" stroke-width="3"/>'
                f'<rect x="30" y="30" width="40" height="40" fill="none" stroke="{a}" stroke-width="2" opacity="0.7"/>'
                f'<rect x="42" y="42" width="16" height="16" fill="{a}"/>')
    if kind == 'ring':
        return stroke('M72 26A32 32 0 1 0 72 74', 7)
    if kind == 'face':
        return pix(['.##...##.', '.##...##.', '.........', '#.......#', '.#.....#.', '..#####..'], 16, 20, 8.6)
    if kind == 'trace':
        d = 'M10 30H34L44 40V70L56 82H90M10 60H26M60 20V44L76 60H92M40 90V74'
        nodes = ''.join(f'<circle cx="{x}" cy="{y}" r="4.5" fill="{a}"/>' for x, y in [(10,30),(10,60),(60,20),(92,60),(90,82),(40,90)])
        return stroke(d, 3) + nodes
    if kind == 'pulse':
        return stroke('M6 52H30L38 24L50 80L60 36L66 52H94', 4)
    return ''

def on_top(ic, kind, cx, cy, a, b, extra=''):
    m = f'matrix({f(a/100)} {f(-b/100)} {f(a/100)} {f(b/100)} {f(cx-a)} {f(cy)})'
    ic.add(f'<g transform="{m}">{motif(ic, kind)}{extra}</g>')

# ---- isometric chip -------------------------------------------------------
def iso_chip(ic, cx=128, cy=108, a=78, b=45, t=22, motif_kind='square', legs=4, backlegs=True,
             leg_h=18, die=False, notch=True, glow_pool=True, stroke_w=2, top_flat=None, screws=False,
             legstyle='hang', label=None):
    p = ic.p
    top = top_flat or ic.grad(p['ta'], p['tb'])
    L, T, R, B = (cx-a, cy), (cx, cy-b), (cx+a, cy), (cx, cy+b)
    if glow_pool:
        gl = ic.blur(14)
        ic.add(f'<ellipse cx="{cx}" cy="{cy+b+t+leg_h-2}" rx="{a*.95}" ry="{b*.55}" fill="#000" opacity="0.5"/>')
        ic.add(f'<ellipse cx="{cx}" cy="{cy+b+t+leg_h-4}" rx="{a*.7}" ry="{b*.3}" fill="{p["glow"]}" opacity="0.28" filter="{gl}"/>')
    # back legs peeking over the two rear edges
    if backlegs:
        gp = []
        for i in range(legs):
            f0 = (i+.5)/legs
            for (P0, P1, sgn) in ((L, T, -1), (T, R, 1)):
                x = P0[0]+(P1[0]-P0[0])*f0; y = P0[1]+(P1[1]-P0[1])*f0
                w = a/legs*.46
                dx = (P1[0]-P0[0])/a*w*.5; dy = (P1[1]-P0[1])/a*w*.5
                gp.append(f'<path d="M{f(x-dx)} {f(y-dy)}l{f(sgn*7)} {f(-4)}l{f(2*dx)} {f(2*dy)}l{f(-sgn*7)} 4z"/>')
        ic.add(f'<g fill="{p["pin"]}" opacity="0.55">{"".join(gp)}</g>')
    # front legs
    if legs:
        gp = []
        n = legs*2
        for i in range(n):
            f0 = (i+.5)/n
            for (P0, P1) in ((L, B), (B, R)):
                if (P0 is L and f0 >= .98) : continue
                x = P0[0]+(P1[0]-P0[0])*f0; y = P0[1]+(P1[1]-P0[1])*f0 + t
                w = a/n*.55
                dx = (P1[0]-P0[0])/a*w*.5; dy = (P1[1]-P0[1])/a*w*.5
                if legstyle == 'hang':
                    gp.append(f'<path d="M{f(x-dx)} {f(y-dy)}l{f(2*dx)} {f(2*dy)}v{leg_h}l{f(-2*dx)} {f(-2*dy)}z"/>')
                else:  # gull-wing
                    gp.append(f'<path d="M{f(x-dx)} {f(y-dy-t*.6)}l{f(2*dx)} {f(2*dy)}v{t*.6+leg_h*.6}l{f(-2*dx)} {f(-2*dy)}z"/>')
        ic.add(f'<g fill="{p["pin"]}">{"".join(gp)}</g>')
    # body
    ic.add(f'<path d="M{L[0]} {L[1]}L{B[0]} {B[1]}V{B[1]+t}L{L[0]} {L[1]+t}Z" fill="{p["sl"]}"/>')
    ic.add(f'<path d="M{B[0]} {B[1]}L{R[0]} {R[1]}V{R[1]+t}L{B[0]} {B[1]+t}Z" fill="{p["sr"]}"/>')
    ic.add(f'<path d="M{B[0]} {B[1]}V{B[1]+t}" stroke="{p["edge"]}" stroke-width="1.2" opacity="0.35"/>')
    ic.add(f'<path d="M{T[0]} {T[1]}L{R[0]} {R[1]}L{B[0]} {B[1]}L{L[0]} {L[1]}Z" fill="{top}"/>')
    # bevel highlights
    ic.add(f'<path d="M{L[0]} {L[1]}L{T[0]} {T[1]}L{R[0]} {R[1]}" fill="none" stroke="#fff" stroke-width="1.6" opacity="0.28"/>')
    ic.add(f'<path d="M{T[0]} {T[1]}L{R[0]} {R[1]}L{B[0]} {B[1]}L{L[0]} {L[1]}Z" fill="none" stroke="{p["edge"]}" stroke-width="{stroke_w}" opacity="0.5" stroke-linejoin="round"/>')
    extra = ''
    if die:
        extra += (f'<rect x="8" y="8" width="84" height="84" rx="3" fill="#000" opacity="0.38"/>'
                  f'<rect x="8" y="8" width="84" height="84" rx="3" fill="none" stroke="{p["edge"]}" stroke-width="1.4" opacity="0.6"/>')
    if screws:
        for (x, y) in ((4, 4), (96, 4), (4, 96), (96, 96)):
            extra += f'<circle cx="{x}" cy="{y}" r="2.6" fill="{p["pin"]}" opacity="0.85"/>'
    if notch:
        extra += f'<circle cx="8" cy="92" r="3.4" fill="#000" opacity="0.5"/><circle cx="8" cy="92" r="3.4" fill="none" stroke="{p["edge"]}" stroke-width="1" opacity="0.5"/>'
    on_top(ic, motif_kind, cx, cy, a, b, extra=extra) if False else None
    m = f'matrix({f(a/100)} {f(-b/100)} {f(a/100)} {f(b/100)} {f(cx-a)} {f(cy)})'
    ic.add(f'<g transform="{m}">{extra}{motif(ic, motif_kind) if motif_kind else ""}</g>')
    return dict(L=L, T=T, R=R, B=B, t=t)

# ---- flat (top-down) chip -------------------------------------------------
def flat_chip(ic, cx=128, cy=128, s=116, pins=7, pin_len=18, motif_kind='square', rot=0, qfp=True,
              r=14, die=True, traces=True, ring=False):
    p = ic.p
    ic.add(f'<g transform="rotate({rot} {cx} {cy})">')
    h = s/2
    gp = ic.blur(10)
    ic.add(f'<rect x="{cx-h-2}" y="{cy-h-2}" width="{s+4}" height="{s+4}" rx="{r+2}" fill="{p["glow"]}" opacity="0.22" filter="{gp}"/>')
    pw = s/pins*.5
    legs = []
    sides = [(0, -1), (0, 1), (-1, 0), (1, 0)] if qfp else [(0, -1), (0, 1)]
    for i in range(pins):
        o = -h + (i+.5)*s/pins - pw/2
        for (sx, sy) in sides:
            if sy:  legs.append(f'<rect x="{f(cx+o)}" y="{f(cy+ (h if sy>0 else -h-pin_len))}" width="{f(pw)}" height="{pin_len}" rx="1.5"/>')
            else:   legs.append(f'<rect x="{f(cx+(h if sx>0 else -h-pin_len))}" y="{f(cy+o)}" width="{pin_len}" height="{f(pw)}" rx="1.5"/>')
    ic.add(f'<g fill="{p["pin"]}">{"".join(legs)}</g>')
    body = ic.grad(p['ta'], p['tb'])
    ic.add(f'<rect x="{cx-h}" y="{cy-h}" width="{s}" height="{s}" rx="{r}" fill="{p["sl"]}"/>')
    ic.add(f'<rect x="{cx-h+3}" y="{cy-h+3}" width="{s-6}" height="{s-6}" rx="{r-3}" fill="{body}"/>')
    ic.add(f'<rect x="{cx-h+3}" y="{cy-h+3}" width="{s-6}" height="{s-6}" rx="{r-3}" fill="none" stroke="{p["edge"]}" stroke-width="1.6" opacity="0.5"/>')
    ic.add(f'<circle cx="{cx-h+16}" cy="{cy-h+16}" r="4.5" fill="#000" opacity="0.5"/><circle cx="{cx-h+16}" cy="{cy-h+16}" r="4.5" fill="none" stroke="{p["edge"]}" stroke-width="1" opacity="0.6"/>')
    ic.add('</g>')
    ds = s*.62
    sc = ds/100
    ic.add(f'<g transform="translate({f(cx-ds/2)} {f(cy-ds/2)}) scale({f(sc)})">')
    if die:
        ic.add(f'<rect x="-4" y="-4" width="108" height="108" rx="6" fill="#000" opacity="0.42"/><rect x="-4" y="-4" width="108" height="108" rx="6" fill="none" stroke="{p["edge"]}" stroke-width="1.6" opacity="0.6"/>')
    ic.add(motif(ic, motif_kind))
    ic.add('</g>')

# ---- the 30 concepts ------------------------------------------------------
def build():
    out = {}
    def new(name, pal): ic = Icon(name, pal); out[name] = ic; return ic

    # 01 refined original
    ic = new('01-midnight-classic', 'midnight'); background(ic, deco='grid'); iso_chip(ic, motif_kind='square', die=True, legs=4); end_bg(ic)
    # 02 synthwave sine
    ic = new('02-synthwave', 'synth'); background(ic, deco='horizon'); iso_chip(ic, motif_kind='sine', die=True, legs=5); end_bg(ic)
    # 03 amber CRT bars
    ic = new('03-amber-crt', 'amber'); background(ic, deco='scan'); iso_chip(ic, motif_kind='bars', die=True, legs=4); end_bg(ic)
    # 04 phosphor invader
    ic = new('04-phosphor-invader', 'phosphor'); background(ic, deco='scan'); iso_chip(ic, motif_kind='invader', die=True, legs=4); end_bg(ic)
    # 05 ice sawtooth
    ic = new('05-ice-saw', 'ice'); background(ic, deco='dots'); iso_chip(ic, motif_kind='saw', die=True, legs=5); end_bg(ic)
    # 06 ember play
    ic = new('06-ember-play', 'ember'); background(ic, deco='rays'); iso_chip(ic, motif_kind='play', die=True, legs=4); end_bg(ic)
    # 07 violet triangle wave
    ic = new('07-violet-tri', 'violet'); background(ic, deco='stars'); iso_chip(ic, motif_kind='tri', die=True, legs=4); end_bg(ic)
    # 08 graphite die
    ic = new('08-graphite-die', 'graphite'); background(ic, deco='grid'); iso_chip(ic, motif_kind='die', die=False, legs=6, screws=True); end_bg(ic)
    # 09 gold note
    ic = new('09-gold-note', 'gold'); background(ic, deco='rays'); iso_chip(ic, motif_kind='note', die=True, legs=4); end_bg(ic)
    # 10 gameboy heart
    ic = new('10-gb-heart', 'gb'); background(ic, deco='dots'); iso_chip(ic, motif_kind='heart', die=True, legs=4); end_bg(ic)
    # 11 sunset pulse
    ic = new('11-sunset-pulse', 'sunset'); background(ic, deco='horizon'); iso_chip(ic, motif_kind='pulse', die=True, legs=5); end_bg(ic)
    # 12 mint waveform
    ic = new('12-mint-wave', 'mint'); background(ic, deco='pcb'); iso_chip(ic, motif_kind='wave', die=True, legs=5); end_bg(ic)
    # 13 flat QFP, midnight square wave
    ic = new('13-flat-qfp', 'midnight'); background(ic, deco='pcb'); flat_chip(ic, motif_kind='square', pins=7); end_bg(ic)
    # 14 flat DIP rotated, synth
    ic = new('14-flat-dip-tilt', 'synth'); background(ic, deco='grid'); flat_chip(ic, motif_kind='sine', pins=6, qfp=False, rot=-18, s=104); end_bg(ic)
    # 15 flat phosphor trace
    ic = new('15-flat-circuit', 'phosphor'); background(ic, deco='pcb'); flat_chip(ic, motif_kind='trace', pins=8, s=120, pin_len=14); end_bg(ic)
    # 16 flat amber play, circle badge
    ic = new('16-badge-amber', 'amber'); background(ic, shape='circle', deco='rays'); flat_chip(ic, motif_kind='play', pins=6, s=100, pin_len=15); end_bg(ic)
    # 17 hex badge ice
    ic = new('17-hex-ice', 'ice'); background(ic, shape='hex', deco='dots'); iso_chip(ic, cy=112, a=70, b=40, t=20, motif_kind='pulse', die=True, legs=4); end_bg(ic)
    # 18 circle ember saw
    ic = new('18-round-ember', 'ember'); background(ic, shape='circle', deco='scan'); iso_chip(ic, cy=112, a=70, b=40, t=20, motif_kind='saw', die=True, legs=4); end_bg(ic)
    # 19 mascot face
    ic = new('19-mascot-mint', 'mint'); background(ic, deco='dots'); iso_chip(ic, motif_kind='face', die=False, legs=4, notch=False); end_bg(ic)
    # 20 mascot violet
    ic = new('20-mascot-violet', 'violet'); background(ic, deco='stars'); iso_chip(ic, motif_kind='face', die=True, legs=5, notch=False); end_bg(ic)
    # 21 stacked chips
    ic = new('21-stacked-synth', 'synth'); background(ic, deco='horizon')
    iso_chip(ic, cy=134, a=64, b=37, t=14, motif_kind=None, legs=4, leg_h=14, glow_pool=True, backlegs=False, notch=False)
    iso_chip(ic, cy=104, a=64, b=37, t=14, motif_kind='sine', legs=0, glow_pool=False, backlegs=False, die=True)
    end_bg(ic)
    # 22 floating layers (exploded)
    ic = new('22-exploded-ice', 'ice'); background(ic, deco='grid')
    iso_chip(ic, cy=170, a=66, b=38, t=10, motif_kind='trace', legs=5, leg_h=12, glow_pool=True, backlegs=False, notch=False)
    ic.add(f'<path d="M128 138V108M96 156V124M160 156V124" stroke="{ic.p["glow"]}" stroke-width="1.4" stroke-dasharray="3 4" opacity="0.5"/>')
    iso_chip(ic, cy=108, a=66, b=38, t=8, motif_kind='pulse', legs=0, glow_pool=False, backlegs=False, die=True, top_flat=ic.grad(ic.p['ta'], ic.p['tb']))
    end_bg(ic)
    # 23 big iso with equalizer 3D bars on top
    ic = new('23-prism-bars', 'amber'); background(ic, deco='scan')
    info = iso_chip(ic, motif_kind=None, legs=4, die=True)
    a, b, cx, cy = 78, 45, 128, 108
    def pt(u, v): return (cx-a+(u+v)*a/100, cy+(v-u)*b/100)
    hs = [18, 30, 44, 26, 38]
    for i, h in enumerate(hs):
        u0, u1 = 18+i*13, 18+i*13+9
        v0, v1 = 36, 62
        # draw back to front: increasing u first? (u axis goes up-right, v down-right) => draw small v/large u first
        A, Bp, C, D = pt(u0, v0), pt(u1, v0), pt(u1, v1), pt(u0, v1)
        up = lambda q: (q[0], q[1]-h)
        ic.add(f'<path d="M{f(D[0])} {f(D[1])}L{f(C[0])} {f(C[1])}V{f(C[1]-h)}L{f(D[0])} {f(D[1]-h)}Z" fill="{ic.p["sl"]}"/>')
        ic.add(f'<path d="M{f(C[0])} {f(C[1])}L{f(Bp[0])} {f(Bp[1])}V{f(Bp[1]-h)}L{f(C[0])} {f(C[1]-h)}Z" fill="{ic.p["sr"]}"/>')
        gl = ic.blur(3)
        ic.add(f'<path d="M{f(A[0])} {f(A[1]-h)}L{f(Bp[0])} {f(Bp[1]-h)}L{f(C[0])} {f(C[1]-h)}L{f(D[0])} {f(D[1]-h)}Z" fill="{ic.p["glow"]}" opacity="0.7" filter="{gl}"/>')
        ic.add(f'<path d="M{f(A[0])} {f(A[1]-h)}L{f(Bp[0])} {f(Bp[1]-h)}L{f(C[0])} {f(C[1]-h)}L{f(D[0])} {f(D[1]-h)}Z" fill="{ic.p["acc"]}"/>')
    end_bg(ic)
    # 24 socketed chip
    ic = new('24-socket-gb', 'gb'); background(ic, deco='pcb')
    ic.add(f'<path d="M128 78L214 128L128 178L42 128Z" fill="#000" opacity="0.5"/>')
    ic.add(f'<path d="M128 78L214 128L128 178L42 128Z" fill="none" stroke="{ic.p["edge"]}" stroke-width="2" opacity="0.5"/>')
    ic.add(f'<path d="M42 128L128 178V190L42 140ZM128 178L214 128V140L128 190Z" fill="{ic.p["sl"]}"/>')
    iso_chip(ic, cy=104, a=66, b=38, t=18, motif_kind='note', die=True, legs=0, glow_pool=False, backlegs=False)
    end_bg(ic)
    # 25 chip with sound arcs
    ic = new('25-arcs-violet', 'violet'); background(ic, deco='dots')
    for i, r in enumerate((104, 86, 68)):
        ic.add(f'<path d="M{128-r*.9} {110-r*.45}A{r} {r} 0 0 1 {128+r*.9} {110-r*.45}" stroke="{ic.p["glow"]}" stroke-width="3" fill="none" opacity="{0.45-0.12*i:.2f}" stroke-linecap="round" transform="translate(0 -4)"/>')
    iso_chip(ic, cy=126, a=62, b=36, t=18, motif_kind='sine', die=True, legs=4, leg_h=14); end_bg(ic)
    # 26 vinyl chip: round die inside chip
    ic = new('26-vinyl-graphite', 'graphite'); background(ic, shape='circle', deco='dots')
    iso_chip(ic, cy=112, a=70, b=40, t=20, motif_kind=None, die=False, legs=4)
    a, b, cx, cy = 70, 40, 128, 112
    m = f'matrix({f(a/100)} {f(-b/100)} {f(a/100)} {f(b/100)} {f(cx-a)} {f(cy)})'
    ic.add(f'<g transform="{m}"><circle cx="50" cy="50" r="38" fill="#05070a"/>' +
           ''.join(f'<circle cx="50" cy="50" r="{r}" fill="none" stroke="{ic.p["pin"]}" stroke-width="0.8" opacity="0.35"/>' for r in (34, 28, 22)) +
           f'<circle cx="50" cy="50" r="12" fill="{ic.p["glow"]}" opacity="0.9"/><circle cx="50" cy="50" r="3" fill="#05070a"/>'
           f'<path d="M50 12A38 38 0 0 1 88 50" stroke="#fff" stroke-width="2" fill="none" opacity="0.5"/></g>')
    end_bg(ic)
    # 27 crystal facet chip (gold on black, square bg)
    ic = new('27-gold-bold', 'gold'); background(ic, shape='square', deco='rays'); iso_chip(ic, a=84, b=48, cy=106, t=24, motif_kind='square', die=True, legs=4, screws=True); end_bg(ic)
    # 28 flat QFP ember (rotated 45 diamond)
    ic = new('28-diamond-ember', 'ember'); background(ic, deco='pcb'); flat_chip(ic, motif_kind='wave', pins=6, s=100, rot=45, pin_len=14); end_bg(ic)
    # 29 minimal sunset, thick-line
    ic = new('29-sunset-mono', 'sunset'); background(ic, deco='horizon'); iso_chip(ic, cy=112, a=74, b=42, t=18, motif_kind='tri', die=False, legs=3, leg_h=14, notch=False); end_bg(ic)
    # 30 mint dip tilt
    ic = new('30-mint-dip', 'mint'); background(ic, deco='grid'); flat_chip(ic, motif_kind='pulse', pins=5, qfp=False, rot=22, s=104, pin_len=20); end_bg(ic)
    return out

if __name__ == '__main__':
    here = os.path.dirname(os.path.abspath(__file__))
    icons = build()
    for k, ic in icons.items():
        open(os.path.join(here, k + '.svg'), 'w').write(ic.svg())
    cells = ''.join(f'<figure><img src="{k}.svg"><figcaption>{k}</figcaption></figure>' for k in icons)
    open(os.path.join(here, 'index.html'), 'w').write(
        '<!doctype html><meta charset=utf-8><title>Chippy icon concepts</title><style>'
        'body{background:#0b0c10;color:#aab;font:13px system-ui;margin:24px}'
        'main{display:grid;grid-template-columns:repeat(auto-fill,minmax(200px,1fr));gap:22px}'
        'figure{margin:0;text-align:center}img{width:100%;border-radius:22%}</style><main>' + cells + '</main>')
    print(len(icons), 'icons')
