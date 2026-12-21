#!/usr/bin/env python3
"""Portable entry point for the Bluetooth LE provider fixtures."""
from pathlib import Path
import runpy
import sys

root = Path(__file__).resolve().parent.parent
fixtures = root / "packages" / "bluetooth" / "fixtures"
sys.path.insert(0, str(fixtures))
runpy.run_path(str(fixtures / "check.py"), run_name="__main__")
