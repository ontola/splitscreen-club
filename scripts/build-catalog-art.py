"""Build offline lobby artwork from actual gameplay captures, never game colors.

Usage: python scripts/build-catalog-art.py --captures <LOVE save directory>
The checked-in PNGs are the source for republishing; --embed refreshes metadata.
The checked-in *-illustrated.png exports are embedded as they are. The full-size
AI masters (*-illustrated-source.png) are not in the repository: they live in the
GameNight project archive (archive/gamenight/catalog/art/). Pass that folder as
--sources to re-export the illustrated covers and icons from them; screenshots stay real.
Requires Pillow. Outputs fit the protocol's 256 KiB / 1024px artwork limits.
"""
import argparse, base64, json
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont, ImageOps
ROOT = Path(__file__).resolve().parents[1]
SOURCES = {
 'neon-trails': 'gamenight-love-party/catalog-neon-trails.png',
 'blast-party': 'gamenight-love-party/catalog-blast-party.png',
 'volley-trouble': 'volley-trouble/preview-beach.png',
 'bubble-buddies': 'gamenight-coop-arcade/preview-bubbles.png',
}
# Tiny game-specific glyphs derived from the games' mechanics. Palette stays
# shared across the icon family; a publisher can replace any PNG independently.
def icon(game):
 im=Image.new('RGBA',(32,32),(15,21,34,255));d=ImageDraw.Draw(im)
 ink='#e5ecf5';accent='#6be4d7'
 if game=='neon-trails': d.line([(5,25),(5,10),(15,10),(15,20),(26,20),(26,5)],fill=accent,width=4)
 elif game=='blast-party':
  d.ellipse((5,11,23,29),fill=ink);d.line([(18,12),(20,6),(26,6)],fill=accent,width=2);d.rectangle((25,3,28,6),fill='#ffc565')
 elif game in ('volley-trouble','bubble-buddies'):
  for box in ([(5,5,27,27)] if game=='volley-trouble' else [(3,3,17,17),(14,13,29,28),(4,22,10,28)]):d.ellipse(box,outline=accent,width=2)
  if game=='volley-trouble':d.arc((7,5,22,27),-80,90,fill=ink,width=2);d.line([(7,21),(25,12)],fill=ink,width=2)
 else:d.rectangle((6,24,26,28),fill=accent);d.ellipse((12,6,20,14),fill=ink)
 return im.resize((64,64),Image.Resampling.NEAREST)

def main():
 ap=argparse.ArgumentParser(description=__doc__);ap.add_argument('--captures',type=Path);ap.add_argument('--embed',action='store_true')
 ap.add_argument('--sources',type=Path,help='folder with <game>/{cover,icon}-illustrated-source.png masters (Splitscreen Club project archive: archive/gamenight/catalog/art); re-exports the illustrated art from them');a=ap.parse_args()
 if not a.captures and not a.embed:ap.error('supply --captures or --embed')
 font=ImageFont.truetype(str(ROOT/'scripts/fonts/FairfaxSM.ttf'),22)
 for game,source in SOURCES.items():
  meta_path=ROOT/'catalog/games'/f'{game}.json'
  if not meta_path.exists():print(f'{game}: no catalog/games/{game}.json, skipped');continue
  meta=json.loads(meta_path.read_text(encoding="utf-8"));out=ROOT/'catalog/art'/game;out.mkdir(parents=True,exist_ok=True)
  if a.captures:
   shot=Image.open(a.captures/source).convert('RGB');shot.thumbnail((512,320));shot.save(out/'screenshot.png',optimize=True)
   cover=ImageOps.fit(shot,(216,288),method=Image.Resampling.LANCZOS)
   d=ImageDraw.Draw(cover);d.rectangle((0,206,216,288),fill='#0f1522')
   words=meta['title'].upper().split();lines=[];line=''
   for word in words:
    candidate=(line+' '+word).strip()
    if d.textlength(candidate,font=font)>190 and line:lines.append(line);line=word
    else:line=candidate
   lines.append(line)
   for i,line in enumerate(lines):d.text((12,216+i*25),line,font=font,fill='#f4f7ff')
   cover.save(out/'cover.png',optimize=True);icon(game).save(out/'icon.png',optimize=True)
  for field in ('cover','icon','screenshot'):
   asset=out/f'{field}.png'
   illustrated=out/f'{field}-illustrated.png'
   master=a.sources/game/f'{field}-illustrated-source.png' if a.sources else None
   if field != 'screenshot' and master and not master.exists() and illustrated.exists():
    raise SystemExit(f'{game}: --sources has no {master.name}; it is needed to re-export {illustrated.relative_to(ROOT)}. '
                     'The masters are in the Splitscreen Club project archive (archive/gamenight/catalog/art/<game>/). '
                     'Omit --sources to embed the checked-in export.')
   if field != 'screenshot' and illustrated.exists() and not (master and master.exists()):
    asset=illustrated
   if field != 'screenshot' and master and master.exists():
    asset=illustrated
    size=(288,384) if field=='cover' else (64,64)
    with Image.open(master) as original:
     exported=ImageOps.contain(original.convert('RGB'),size,method=Image.Resampling.LANCZOS)
     exported.save(asset,optimize=True)
   data=asset.read_bytes();assert len(data)<=256*1024
   with Image.open(asset) as check: assert max(check.size)<=1024
   meta[field]='data:image/png;base64,'+base64.b64encode(data).decode()
  meta.pop('color',None)
  meta_path.write_text(json.dumps(meta,indent=2,ensure_ascii=False)+'\n',encoding='utf-8')
  print(game)
if __name__=='__main__':main()
