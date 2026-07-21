#!/usr/bin/env python3
"""Regenerate icon-kit PNGs (requires Pillow + monorepo brand/derived/mark-flat-512.png).

Run from monorepo-adjacent Sources tree. Writes icons/*.png for all product names.
This file is a stub entry — full generator lives in session tooling; prefer committed
PNG assets under icons/ as truth for OTA (do not require Pillow on target host).
"""
print("icon-kit assets are committed under icons/.")
print("To redesign: open ADAPTATION.md brand constraints and re-export 48..512 PNGs.")
print("Install path never runs this script.")
