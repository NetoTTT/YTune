# Builds ytune-icons.ttf ("YTune Icons"): the Segoe Fluent Icons codepoints the UI uses, drawn from
# Microsoft's Fluent UI System Icons (MIT, see LICENSE-fluentui-system-icons.txt). Used where Segoe
# Fluent Icons does not exist (Linux). Inputs, from the fonts/ folder of
# github.com/microsoft/fluentui-system-icons, saved next to this script: FluentSystemIcons-Regular.ttf/.json
# as reg.ttf/reg.json and FluentSystemIcons-Filled.ttf/.json as fill.ttf/fill.json. A trailing * = filled.
import json, sys
from fontTools.ttLib import TTFont
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.boundsPen import BoundsPen
# Optical nudges (font units) for glyphs whose box centre is not their visual centre.
NUDGE = {0xE768: (60, 0), 0xE892: (50, 0), 0xE893: (50, 0)}
M = {
 0xE768:"play",0xE769:"pause",0xE892:"previous",0xE893:"next",0xE767:"speaker_2",0xE74F:"speaker_mute",
 0xE721:"search",0xE71B:"link",0xE70D:"chevron_down",0xE70E:"chevron_up",0xEB52:"heart*",0xEB51:"heart",
 0xE8E1:"thumb_like",0xE8E0:"thumb_dislike",0xE735:"star*",0xE711:"dismiss",0xE923:"square_multiple",
 0xE922:"maximize",0xE921:"subtract",0xE8F1:"library",0xE8EE:"arrow_repeat_all",0xE8ED:"arrow_repeat_1",
 0xE8D6:"music_note_2",0xE8BB:"dismiss",0xE8B1:"arrow_shuffle",0xE8A7:"open",0xE80F:"home",0xE77B:"person",
 0xE700:"line_horizontal_3",0xE718:"pin",0xE840:"pin*",0xE751:"arrow_enter_left",0xE73E:"checkmark",0xE72B:"arrow_left",0xE713:"settings",
 # which YTune a room member runs: Lite (desktop), TUI (terminal), Android (phone)
 0xE977:"desktop",0xE756:"window_console",0xE8EA:"phone",
}
src = {k:(TTFont(k+'.ttf'), json.load(open(k+'.json'))) for k in ('reg','fill')}
upm = src['reg'][0]['head'].unitsPerEm
order=['.notdef']; glyphs={}; cmap={}; adv={}
p=TTGlyphPen(None); glyphs['.notdef']=p.glyph(); adv['.notdef']=(upm,0)
for cp,name in sorted(M.items()):
    filled=name.endswith('*'); name=name.rstrip('*'); k='fill' if filled else 'reg'
    f,j=src[k]
    key=next((f"ic_fluent_{name}_{s}_{'filled' if filled else 'regular'}" for s in (20,24,16,28) if f"ic_fluent_{name}_{s}_{'filled' if filled else 'regular'}" in j),None)
    if not key: sys.exit("missing "+name)
    gname=f.getBestCmap()[j[key]]
    gs=f.getGlyphSet(); pen=TTGlyphPen(None)
    sc=upm/f['head'].unitsPerEm
    # centre the glyph in the em box: the source icons sit at x=0 and render off-centre otherwise
    bp=BoundsPen(gs); gs[gname].draw(bp); x0,y0,x1,y1=bp.bounds
    nx,ny=NUDGE.get(cp,(0,0))
    dx=(upm-(x0+x1)*sc)/2+nx; dy=(upm-(y0+y1)*sc)/2+ny
    gs[gname].draw(TransformPen(pen,(sc,0,0,sc,dx,dy)))
    g=f"u{cp:04X}"; order.append(g); glyphs[g]=pen.glyph(); cmap[cp]=g
    adv[g]=(upm, 0)
fb=FontBuilder(upm,isTTF=True); fb.setupGlyphOrder(order); fb.setupCharacterMap(cmap)
fb.setupGlyf(glyphs); fb.setupHorizontalMetrics(adv)
asc=src['reg'][0]['hhea'].ascent; desc=src['reg'][0]['hhea'].descent
fb.setupHorizontalHeader(ascent=asc,descent=desc)
fb.setupNameTable({"familyName":"YTune Icons","styleName":"Regular"})
fb.setupOS2(sTypoAscender=asc,sTypoDescender=desc,usWinAscent=asc,usWinDescent=-desc); fb.setupPost()
fb.save('ytune-icons.ttf'); print('ok', len(order), upm, asc, desc)
