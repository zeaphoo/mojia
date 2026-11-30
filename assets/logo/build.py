#!/usr/bin/env python3
"""mojia 标志 —— 单一数据源（改这里的数字即可复现全部资产）

几何（96 × 96 网格）
  外壳圆角 14 · 圆环 r42 / 笔画 5.2
  钟身 上宽 42 → 下宽 54，身高 43（y29–y72），钟口内凹 6
  枚 2×3（r2.15，间距 6.5 / 8.5）· 钮 环 r4 / 笔画 3.4 + 颈 4
字标
  Inter Medium + cv11（单层 a），字距 0，帽高 46
"""
import os
import subprocess
from pathlib import Path

# ---------------------------------------------------------------- 规范常量
INK, PAPER, CREAM, OCHRE = "#14161C", "#F2F4F8", "#F2EDE2", "#8A5F1B"
G, RX = 96, 14
R_RING, W_RING = 42, 5.2
TW, BW, TOP, BOT, MOUTH = 42, 54, 29, 72, 6
DOT_R, DOT_DX, DOT_DY, DOT_Y = 2.15, 6.5, 8.5, 36
KNOB_R, KNOB_W, KNOB_STEM = 4.0, 3.4, 4.0
CAP, TRACK, FONT = 46.0, 0.0, os.path.expanduser("~/.fonts/Inter-Medium.ttf")
FEATURES = {"cv11": True}          # 单层 a

OUT = Path(__file__).parent
PNG = OUT / "png"
PNG.mkdir(parents=True, exist_ok=True)


# ---------------------------------------------------------------- 标志
def bell_path():
    xt0, xt1 = 48 - TW / 2, 48 + TW / 2
    xb0, xb1 = 48 - BW / 2, 48 + BW / 2
    rt, rb = 2.3, 1.1
    return (f'M {xt0+rt} {TOP} H {xt1-rt} Q {xt1} {TOP} {xt1} {TOP+rt} '
            f'L {xb1} {BOT-rb} Q {xb1} {BOT} {xb1-rb} {BOT} '
            f'Q 48 {BOT-MOUTH} {xb0+rb} {BOT} Q {xb0} {BOT} {xb0} {BOT-rb} '
            f'L {xt0} {TOP+rt} Q {xt0} {TOP} {xt0+rt} {TOP} Z')


def mark_paint(fg, dots=True, gid="a"):
    """圆环 + 编钟，用 mask 绘制：与底色无关（可用于透明底、浅色底）"""
    ky = TOP - KNOB_STEM
    m = [f'<mask id="m{gid}"><rect width="{G}" height="{G}" fill="#000"/>',
         f'<circle cx="48" cy="48" r="{R_RING}" fill="none" stroke="#fff" stroke-width="{W_RING}"/>',
         f'<path d="{bell_path()}" fill="#fff"/>',
         f'<rect x="46.7" y="{ky}" width="2.6" height="{KNOB_STEM+1}" fill="#fff"/>',
         f'<circle cx="48" cy="{ky-KNOB_R+1.1}" r="{KNOB_R}" fill="none" stroke="#fff" '
         f'stroke-width="{KNOB_W}"/>']
    if dots:
        m += [f'<circle cx="{48+dx}" cy="{DOT_Y+dy}" r="{DOT_R}" fill="#000"/>'
              for dx in (-DOT_DX, 0, DOT_DX) for dy in (0, DOT_DY)]
    m.append('</mask>')
    return (f'<defs>{"".join(m)}</defs>'
            f'<rect width="{G}" height="{G}" fill="{fg}" mask="url(#m{gid})"/>')


def icon_svg(fg, bg, dots=True, gid="a"):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {G} {G}" width="512" '
            f'height="512" role="img" aria-label="mojia">'
            f'<rect width="{G}" height="{G}" rx="{RX}" fill="{bg}"/>'
            f'{mark_paint(fg, dots, gid)}</svg>')


def mark_svg(fg, dots=True, gid="a"):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {G} {G}" width="512" '
            f'height="512" role="img" aria-label="mojia">{mark_paint(fg, dots, gid)}</svg>')


# ---------------------------------------------------------------- 字标
def wordmark_geometry(text="mojia", cap=CAP, tracking=TRACK, feats=FEATURES):
    import uharfbuzz as hb
    from fontTools.ttLib import TTFont
    from fontTools.pens.svgPathPen import SVGPathPen
    from fontTools.pens.boundsPen import BoundsPen
    from fontTools.pens.transformPen import TransformPen
    from fontTools.misc.transform import Transform

    blob = hb.Blob.from_file_path(FONT)
    face, hbf = hb.Face(blob), hb.Font(hb.Face(blob))
    upem = face.upem
    buf = hb.Buffer(); buf.add_str(text); buf.guess_segment_properties()
    style = {"kern": True, "liga": True, "cv11": False}
    style.update(feats or {})
    hb.shape(hbf, buf, style)
    tt = TTFont(FONT); gs, order = tt.getGlyphSet(), tt.getGlyphOrder()
    s = cap / (0.727 * upem)
    x, cmds, bnd = 0.0, [], BoundsPen(gs)
    for info, pos in zip(buf.glyph_infos, buf.glyph_positions):
        xf = Transform(s, 0, 0, -s, x + pos.x_offset * s, 0)
        glyph = gs[order[info.codepoint]]
        pen = SVGPathPen(gs)
        glyph.draw(TransformPen(pen, xf)); glyph.draw(TransformPen(bnd, xf))
        cmds.append(pen.getCommands())
        x += (pos.x_advance + tracking * upem) * s
    return " ".join(cmds), bnd.bounds


def wordmark_svg(fg, pad=4.0):
    d, (x0, y0, x1, y1) = wordmark_geometry()
    w, h = x1 - x0 + 2 * pad, y1 - y0 + 2 * pad
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w:.1f} {h:.1f}" '
            f'width="{w*2:.0f}" height="{h*2:.0f}" role="img" aria-label="mojia">'
            f'<g transform="translate({-x0+pad:.2f},{-y0+pad:.2f})" fill="{fg}">'
            f'<path d="{d}"/></g></svg>')


def lockup_svg(fg, bg, gid="k", mark_d=62.0, gap=19.0):
    d, (x0, y0, x1, y1) = wordmark_geometry()
    k = mark_d / (2 * (R_RING + W_RING / 2))
    tx = mark_d + gap
    w = tx + (x1 - x0) + 2
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w:.1f} {G}" '
            f'width="{w*2.2:.0f}" height="{G*2.2:.0f}" role="img" aria-label="mojia">'
            f'<rect width="{w:.1f}" height="{G}" fill="{bg}"/>'
            f'<g transform="translate({(mark_d-96*k)/2:.2f},{53-48*k:.2f}) scale({k:.4f})">'
            f'{mark_paint(fg, True, gid)}</g>'
            f'<g transform="translate({tx-x0:.2f},76)" fill="{fg}"><path d="{d}"/></g></svg>')


# ---------------------------------------------------------------- 导出
def export(svg_text, path):
    path.write_text(svg_text)


def png(svg_text, name, px):
    tmp = OUT / "__tmp.svg"
    tmp.write_text(svg_text)
    subprocess.run(["inkscape", "--export-type=png", f"--export-width={px}",
                    f"--export-filename={PNG/f'{name}-{px}.png'}", str(tmp)],
                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def main():
    dark  = icon_svg(PAPER, INK, gid="dk")
    light = icon_svg(INK, CREAM, gid="lt")
    dark16  = icon_svg(PAPER, INK, dots=False, gid="d16")
    light16 = icon_svg(INK, CREAM, dots=False, gid="l16")

    export(dark,  OUT/"mojia-icon-dark.svg")
    export(light, OUT/"mojia-icon-light.svg")
    export(mark_svg(INK,   gid="mi"), OUT/"mojia-mark-ink.svg")
    export(mark_svg(PAPER, gid="mp"), OUT/"mojia-mark-paper.svg")
    export(wordmark_svg(INK),   OUT/"mojia-wordmark-ink.svg")
    export(wordmark_svg(PAPER), OUT/"mojia-wordmark-paper.svg")
    export(lockup_svg(PAPER, INK,   "kd"), OUT/"mojia-lockup-dark.svg")
    export(lockup_svg(INK,   CREAM, "kl"), OUT/"mojia-lockup-light.svg")

    for px in (512, 256, 128, 64, 48, 32):
        png(dark, "dark", px); png(light, "light", px)
    for px in (24, 16):
        png(dark16, "dark", px); png(light16, "light", px)

    (OUT/"__tmp.svg").unlink(missing_ok=True)
    print("OK ->", OUT)


# 依赖：python3 + fonttools + uharfbuzz + inkscape；字标需要 Inter-Medium.ttf（OFL）


if __name__ == "__main__":
    main()
