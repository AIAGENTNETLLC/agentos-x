#!/usr/bin/env python3
"""Build greeter brand marks from monorepo Brand Pack (premium soft-edge quality).

Product greeter logo must NOT use flecky flat mint alone when a higher-quality
metal master exists. We prefer mark-clear-master / mark-clear-1024, then map
luminance → brand mint #3DF59A while preserving soft AA (never hard-binarize).

GNOME pins logo-bin to dialog BOTTOM in JS — stage PNGs place the mark above
the user list via #lockDialogGroup background.

Usage:
  python3 build-greeter-brand-from-pack.py [--src brand-dir] [--out brand-out-dir]
"""
from __future__ import annotations

import argparse
import sys
from pathlib import Path

try:
    from PIL import Image
except ImportError as e:
    print("build-greeter-brand-from-pack: need Pillow:", e, file=sys.stderr)
    sys.exit(2)

# Brand Pack primary signal (COLOR_SYSTEM.md)
MINT = (0x3D, 0xF5, 0x9A)


def resolve_master(src: Path) -> Path:
    """Highest-quality pack masters first (metal/master), then mint, then in-tree."""
    candidates = [
        Path("/Users/kentlee/project/brand/derived/transparent/mark-clear-master.png"),
        Path("/Users/kentlee/project/brand/derived/transparent/mark-clear-1024.png"),
        Path("/Users/kentlee/project/brand/derived/transparent/mark-clear-512.png"),
        Path("/Users/kentlee/project/brand/derived/transparent/mark-clear-mint-512.png"),
        Path("/srv/agentnet-data/src/project/brand/derived/transparent/mark-clear-master.png"),
        Path("/srv/agentnet-data/src/project/brand/derived/transparent/mark-clear-1024.png"),
        Path("/srv/agentnet-data/src/project/brand/derived/transparent/mark-clear-mint-512.png"),
        src / "mark-clear-master.png",
        src / "mark-clear-512.png",
        src / "mark-clear-mint-512.png",
        src / "mark-clear-mint-256.png",
    ]
    for p in candidates:
        if p.is_file():
            return p
    raise FileNotFoundError(
        "no brand pack master (mark-clear-master/1024/mint-512 under brand/)"
    )


def luminance_to_mint(im: Image.Image) -> Image.Image:
    """Map body luminance to brand mint; keep soft AA; no hard threshold.

    Metal masters become clean mint product marks without fleck artifacts from
    low-res flat mint exports.
    """
    im = im.convert("RGBA")
    px = im.load()
    w, h = im.size
    mr, mg, mb = MINT
    out = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    op = out.load()
    for y in range(h):
        for x in range(w):
            r, g, b, a = px[x, y]
            if a <= 0:
                continue
            # Relative luminance of metal / existing body
            lum = (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0
            # Lift midtones so mint stays vivid on dark greeter canvas
            t = max(0.0, min(1.0, lum ** 0.85))
            # Soft edge: scale RGB by alpha-friendly t, keep original alpha
            nr = int(mr * t + 0.5)
            ng = int(mg * t + 0.5)
            nb = int(mb * t + 0.5)
            # Ensure near-opaque body stays mint-forward (not muddy gray)
            if a > 200 and t > 0.35:
                nr, ng, nb = mr, mg, mb
            elif a > 40:
                # Blend toward mint by coverage
                k = min(1.0, a / 255.0) * min(1.0, t + 0.25)
                nr = int(mr * k + r * (1 - k) * 0.15)
                ng = int(mg * k + g * (1 - k) * 0.15)
                nb = int(mb * k + b * (1 - k) * 0.15)
            op[x, y] = (max(0, min(255, nr)), max(0, min(255, ng)), max(0, min(255, nb)), a)
    return out


def high_quality_mark(master: Path, size: int) -> Image.Image:
    """LANCZOS from largest master, then mint map. Never NEAREST / hard-bin."""
    im = Image.open(master).convert("RGBA")
    # Crop near-empty margins for tighter mark (better greeter scale)
    bbox = im.getbbox()
    if bbox:
        # pad 2%
        x0, y0, x1, y1 = bbox
        pw, ph = im.size
        pad = max(2, int(0.02 * max(pw, ph)))
        x0, y0 = max(0, x0 - pad), max(0, y0 - pad)
        x1, y1 = min(pw, x1 + pad), min(ph, y1 + pad)
        im = im.crop((x0, y0, x1, y1))
    # Fit into square canvas
    side = max(im.size)
    sq = Image.new("RGBA", (side, side), (0, 0, 0, 0))
    ox = (side - im.size[0]) // 2
    oy = (side - im.size[1]) // 2
    sq.paste(im, (ox, oy), im)
    if sq.size[0] != size:
        sq = sq.resize((size, size), Image.Resampling.LANCZOS)
    name = master.name.lower()
    if "mint" in name and "master" not in name and "1024" not in name and "clear-512" not in name:
        # already mint flat — still re-map to clean body
        return luminance_to_mint(sq)
    return luminance_to_mint(sq)


def _load_wordmark_font(size: int):
    """Prefer clean sans for product wordmark; fall back silently."""
    from PIL import ImageFont

    candidates = [
        "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
        "/System/Library/Fonts/Helvetica.ttc",
        "/Library/Fonts/Arial Bold.ttf",
    ]
    for path in candidates:
        try:
            return ImageFont.truetype(path, size=size)
        except OSError:
            continue
    return ImageFont.load_default()


def bake_stage(logo: Image.Image, height: int, logo_size: int = 200) -> Image.Image:
    """Full-height stage: mark + wordmark lockup above the user list zone.

    Product hierarchy (not floating icon alone):
      [ soft mint mark ]
      AgentOS X
    Placed in upper-mid so GNOME user list sits cleanly below.
    """
    from PIL import ImageDraw

    logo_r = logo.resize((logo_size, logo_size), Image.Resampling.LANCZOS)
    stage_w = max(logo_size + 120, 420)
    stage = Image.new("RGBA", (stage_w, height), (0, 0, 0, 0))
    # Optical center of brand block sits ~28–32% of viewport height
    y = max(64, int(height * 0.24) - logo_size // 2)
    y = min(y, max(80, height // 2 - logo_size - 160))
    x = (stage_w - logo_size) // 2
    # soft glow
    glow = logo_r.copy()
    gp = glow.load()
    for j in range(logo_size):
        for i in range(logo_size):
            r, g, b, a = gp[i, j]
            if a > 0:
                gp[i, j] = (MINT[0], MINT[1], MINT[2], min(255, int(a * 0.16)))
    small = glow.resize((max(1, logo_size // 4), max(1, logo_size // 4)), Image.Resampling.LANCZOS)
    glow = small.resize((logo_size + 28, logo_size + 28), Image.Resampling.LANCZOS)
    stage.paste(glow, (x - 14, y - 14), glow)
    stage.paste(logo_r, (x, y), logo_r)

    # Wordmark under mark — product, not Ubuntu greeter debris
    draw = ImageDraw.Draw(stage)
    font_size = max(22, int(logo_size * 0.18))
    font = _load_wordmark_font(font_size)
    text = "AgentOS X"
    # textbbox preferred
    try:
        bbox = draw.textbbox((0, 0), text, font=font)
        tw, th = bbox[2] - bbox[0], bbox[3] - bbox[1]
    except Exception:
        tw, th = draw.textsize(text, font=font)
    tx = (stage_w - tw) // 2
    ty = y + logo_size + max(18, int(logo_size * 0.12))
    # soft shadow then white/near-white wordmark
    draw.text((tx + 1, ty + 1), text, font=font, fill=(0, 0, 0, 90))
    draw.text((tx, ty), text, font=font, fill=(245, 245, 247, 255))
    return stage


def soft_ratio(im: Image.Image) -> tuple[float, int, int]:
    alphas = [px[3] for px in im.getdata() if px[3] > 0]
    soft = sum(1 for a in alphas if 20 < a < 250)
    mint_n = sum(
        1
        for r, g, b, a in im.getdata()
        if a > 180 and g > 140 and g > r + 15 and g > b + 15
    )
    ratio = soft / max(1, len(alphas))
    return ratio, soft, mint_n


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--src",
        type=Path,
        default=Path(__file__).resolve().parents[1] / "brand",
        help="desktop-base brand dir (in-tree copies + output)",
    )
    ap.add_argument("--out", type=Path, default=None)
    args = ap.parse_args()
    out = args.out or args.src
    out.mkdir(parents=True, exist_ok=True)

    master = resolve_master(args.src)
    print(f"source={master}")

    mint256 = high_quality_mark(master, 256)
    mint512 = high_quality_mark(master, 512)
    mint256.save(out / "mark-clear-mint-256.png", optimize=True)
    mint512.save(out / "mark-clear-mint-512.png", optimize=True)
    mint256.save(out / "mark-greeter-256.png", optimize=True)
    high_quality_mark(master, 160).save(out / "mark-greeter-opaque-160.png", optimize=True)

    for h in (1080, 1200, 1440, 2160):
        stage = bake_stage(mint512, h, logo_size=200)
        p = out / f"mark-greeter-stage-{h}.png"
        stage.save(p, optimize=True)
        ratio, soft, mint_n = soft_ratio(stage)
        print(f"stage-{h}: mint={mint_n} soft_aa={soft} soft_ratio={ratio:.3f} -> {p.name}")
        if mint_n < 2000:
            print("WARN: stage mint count low", file=sys.stderr)
            return 1
        if ratio < 0.05:
            print("WARN: stage edges look hard-thresholded (dog-chew)", file=sys.stderr)
            return 1
    # quality: greeter-256 soft edge present
    r256, s256, m256 = soft_ratio(mint256)
    print(f"mark-greeter-256: mint={m256} soft_ratio={r256:.3f}")
    if r256 < 0.05:
        print("WARN: greeter-256 hard edges", file=sys.stderr)
        return 1
    print("OK brand-true greeter marks (metal→mint soft AA)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
