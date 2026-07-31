#!/usr/bin/env python3
"""Build greeter brand marks from monorepo Brand Pack (not hard-threshold chews).

Product greeter logo MUST come from brand/derived/transparent/mark-clear-mint-*
(or in-tree copies). GNOME pins logo-bin to the bottom of the dialog in JS, so we
also bake full-height stage PNGs for #lockDialogGroup placement above users.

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


def resolve_mint_master(src: Path) -> Path:
    """Prefer highest-res Brand Pack transparent masters (soft AA), never line-art.

    Order: pack mint-512 → pack master (metal, largest) → in-tree copies → Yu mirror.
    Never use 07b line-nodes or hard-thresholded leftovers.
    """
    candidates = [
        # monorepo Brand Pack first (true product assets)
        Path("/Users/kentlee/project/brand/derived/transparent/mark-clear-mint-512.png"),
        Path("/Users/kentlee/project/brand/derived/transparent/mark-clear-master.png"),
        Path("/Users/kentlee/project/brand/derived/transparent/mark-clear-mint-256.png"),
        Path("/srv/agentnet-data/src/project/brand/derived/transparent/mark-clear-mint-512.png"),
        Path("/srv/agentnet-data/src/project/brand/derived/transparent/mark-clear-master.png"),
        Path("/srv/agentnet-data/src/project/brand/derived/transparent/mark-clear-mint-256.png"),
        # in-tree bake outputs (last resort)
        src / "mark-clear-mint-512.png",
        src / "mark-clear-mint-256.png",
    ]
    for p in candidates:
        if p.is_file():
            return p
    raise FileNotFoundError(
        "no brand pack mint/master (mark-clear-mint-512 or mark-clear-master under brand/)"
    )


def _to_mint_rgba(im: Image.Image) -> Image.Image:
    """Keep alpha AA; force opaque body to brand mint #3DF59A (no hard threshold)."""
    im = im.convert("RGBA")
    px = im.load()
    w, h = im.size
    mint = (0x3D, 0xF5, 0x9A)
    for y in range(h):
        for x in range(w):
            r, g, b, a = px[x, y]
            if a <= 0:
                continue
            # Soft edge: blend mint by alpha, preserve intermediate AA
            if a < 255:
                # premultiply-friendly: keep existing RGB if already green-forward
                if g > r + 10 and g > b + 10:
                    continue
            # Metal / gray body → solid mint, alpha unchanged
            px[x, y] = (mint[0], mint[1], mint[2], a)
    return im


def high_quality_greeter_mark(master: Path, size: int = 256) -> Image.Image:
    """LANCZOS from largest pack master — keep soft AA; never hard-binarize."""
    im = Image.open(master).convert("RGBA")
    # Upscale path: always go through LANCZOS from native size (master can be 847+)
    if im.size[0] != size or im.size[1] != size:
        im = im.resize((size, size), Image.Resampling.LANCZOS)
    # Ensure mint body (master metal may be gray)
    name = master.name.lower()
    if "mint" not in name:
        im = _to_mint_rgba(im)
    return im


def bake_stage(logo: Image.Image, height: int, logo_size: int = 200) -> Image.Image:
    """Transparent full-height canvas; logo high above mid (user list zone)."""
    logo_r = logo.resize((logo_size, logo_size), Image.Resampling.LANCZOS)
    stage = Image.new("RGBA", (logo_size + 64, height), (0, 0, 0, 0))
    # Upper third: clearly above centered user list on 1080–1440 greeters
    y = max(64, int(height * 0.28) - logo_size // 2)
    y = min(y, max(80, height // 2 - logo_size - 80))
    x = (stage.size[0] - logo_size) // 2
    stage.paste(logo_r, (x, y), logo_r)
    return stage


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--src",
        type=Path,
        default=Path(__file__).resolve().parents[1] / "brand",
        help="desktop-base brand dir (in-tree copies + output)",
    )
    ap.add_argument(
        "--out",
        type=Path,
        default=None,
        help="output brand dir (default: --src)",
    )
    args = ap.parse_args()
    out = args.out or args.src
    out.mkdir(parents=True, exist_ok=True)

    master = resolve_mint_master(args.src)
    print(f"source={master}")

    # Keep a copy of pack mint in-tree for offline bake
    mint256 = high_quality_greeter_mark(master, 256)
    mint512 = high_quality_greeter_mark(master, 512)
    mint256.save(out / "mark-clear-mint-256.png", optimize=True)
    mint512.save(out / "mark-clear-mint-512.png", optimize=True)
    # Product greeter install name
    mint256.save(out / "mark-greeter-256.png", optimize=True)
    # Optional 160 for docs (still soft AA, transparent)
    high_quality_greeter_mark(master, 160).save(out / "mark-greeter-opaque-160.png", optimize=True)

    for h in (1080, 1200, 1440, 2160):
        stage = bake_stage(mint512, h, logo_size=200)
        p = out / f"mark-greeter-stage-{h}.png"
        stage.save(p, optimize=True)
        # sanity: mint present, no hard-bin chew (edge has intermediate alpha)
        alphas = [px[3] for px in stage.getdata() if px[3] > 0]
        soft = sum(1 for a in alphas if 20 < a < 250)
        mint_n = sum(
            1
            for r, g, b, a in stage.getdata()
            if a > 180 and g > 140 and g > r + 15 and g > b + 15
        )
        soft_ratio = soft / max(1, len(alphas))
        print(f"stage-{h}: mint={mint_n} soft_aa={soft} soft_ratio={soft_ratio:.3f} -> {p.name}")
        if mint_n < 1500:
            print("WARN: stage mint count low", file=sys.stderr)
            return 1
        if soft_ratio < 0.04:
            print("WARN: stage edges look hard-thresholded (dog-chew)", file=sys.stderr)
            return 1
    print("OK brand-true greeter marks")
    return 0


if __name__ == "__main__":
    sys.exit(main())
