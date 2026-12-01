#!/usr/bin/env python3
"""Kept for older instructions: same as `scripts/patch-android.py --tv`."""
import runpy
import sys
from pathlib import Path

sys.argv = [sys.argv[0], "--tv"]
runpy.run_path(str(Path(__file__).with_name("patch-android.py")), run_name="__main__")
