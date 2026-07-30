#!/usr/bin/env python3
"""Guard greeter logo: brand mint (#3DF59A) or clean white, transparent, not charcoal plate."""
import sys
from collections import Counter
from pathlib import Path

try:
    from PIL import Image
except ImportError:
    print("SKIP no PIL")
    sys.exit(0)

root = Path(__file__).resolve().parents[1] / "src" / "brand"
logo = root / "mark-greeter-256.png"
if not logo.is_file():
    print("FAIL missing", logo)
    sys.exit(1)
im = Image.open(logo).convert("RGBA")
opaque = [(r, g, b) for r, g, b, a in im.getdata() if a >= 200]
if not opaque:
    print("FAIL no opaque pixels")
    sys.exit(1)
top, n = Counter(opaque).most_common(1)[0]
# mint brand or near-white
ok_mint = top == (0x3D, 0xF5, 0x9A) or (abs(top[0]-61)<5 and abs(top[1]-245)<5 and abs(top[2]-154)<5)
ok_white = top[0] > 230 and top[1] > 230 and top[2] > 230
# reject charcoal-field dominant
charcoal = top[0] < 50 and top[1] < 50 and top[2] < 50
if charcoal:
    print("FAIL charcoal dominant", top)
    sys.exit(1)
if not (ok_mint or ok_white):
    print("FAIL unexpected dominant color", top)
    sys.exit(1)
# corners transparent
for p in [(0, 0), (im.width - 1, 0), (0, im.height - 1)]:
    if im.getpixel(p)[3] > 20:
        print("FAIL non-transparent corner", p, im.getpixel(p))
        sys.exit(1)
print("OK greeter logo", top, "opaque", n)
sys.exit(0)
