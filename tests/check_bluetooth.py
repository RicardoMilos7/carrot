#!/usr/bin/env python3
"""Portable entry point for the Bluetooth LE provider fixtures."""
from pathlib import Path
import runpy

root = Path(__file__).resolve().parent.parent
runpy.run_path(str(root / "packages" / "bluetooth" / "fixtures" / "check.py"), run_name="__main__")
