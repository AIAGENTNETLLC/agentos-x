#!/usr/bin/env python3
"""Shipped pure checks: greeter brand resolves to Brand Pack mint masters.

Runs without display. Exercises build-greeter-brand-from-pack.py on real pack paths.
"""
from __future__ import annotations

import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "src" / "scripts" / "build-greeter-brand-from-pack.py"
# monorepo brand pack (preferred truth)
PACK_MINT = Path("/Users/kentlee/project/brand/derived/transparent/mark-clear-mint-512.png")
IN_TREE_MINT = ROOT / "src" / "brand" / "mark-clear-mint-512.png"


def test_script_exists():
    assert SCRIPT.is_file(), f"missing {SCRIPT}"


def test_brand_pack_or_in_tree_mint_exists():
    assert PACK_MINT.is_file() or IN_TREE_MINT.is_file(), (
        "need brand pack mark-clear-mint-512 or in-tree copy"
    )


def test_build_outputs_soft_aa_not_hard_chew():
    from PIL import Image

    with tempfile.TemporaryDirectory() as td:
        out = Path(td)
        # Seed in-tree mint into temp src so resolve finds pack-quality source
        src = out / "srcbrand"
        src.mkdir()
        master = PACK_MINT if PACK_MINT.is_file() else IN_TREE_MINT
        # copy master as pack name
        data = master.read_bytes()
        (src / "mark-clear-mint-512.png").write_bytes(data)
        r = subprocess.run(
            [sys.executable, str(SCRIPT), "--src", str(src), "--out", str(out)],
            capture_output=True,
            text=True,
            check=False,
        )
        assert r.returncode == 0, r.stdout + r.stderr
        greeter = out / "mark-greeter-256.png"
        stage = out / "mark-greeter-stage-1440.png"
        assert greeter.is_file() and stage.is_file()
        im = Image.open(greeter).convert("RGBA")
        # Soft AA present (not hard-bin only 0/255)
        soft = sum(1 for *_, a in im.getdata() if 20 < a < 250)
        mint = sum(
            1
            for r, g, b, a in im.getdata()
            if a > 180 and g > 140 and g > r + 15 and g > b + 15
        )
        assert mint > 500, f"mint too low {mint}"
        assert soft > 50, f"expected soft AA edges, soft={soft} (hard chew?)"
        # Stage has mint high, not only bottom
        st = Image.open(stage).convert("RGBA")
        w, h = st.size
        top = st.crop((0, 0, w, h // 2))
        bot = st.crop((0, h // 2, w, h))
        top_m = sum(
            1
            for r, g, b, a in top.getdata()
            if a > 180 and g > 140 and g > r + 15 and g > b + 15
        )
        bot_m = sum(
            1
            for r, g, b, a in bot.getdata()
            if a > 180 and g > 140 and g > r + 15 and g > b + 15
        )
        assert top_m > bot_m, f"logo should be upper half: top={top_m} bot={bot_m}"


def test_apply_login_brand_prefers_pack_paths():
    text = (ROOT / "src" / "scripts" / "apply-login-brand.sh").read_text(encoding="utf-8")
    assert "mark-clear-mint" in text
    assert "build-greeter-brand-from-pack" in text
    assert "dog-chewed" in text or "hard-threshold" in text


if __name__ == "__main__":
    test_script_exists()
    test_brand_pack_or_in_tree_mint_exists()
    test_build_outputs_soft_aa_not_hard_chew()
    test_apply_login_brand_prefers_pack_paths()
    print("OK greeter brand from pack tests")
