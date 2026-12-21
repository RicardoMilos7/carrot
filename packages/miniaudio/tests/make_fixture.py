"""Regenerate the original PCM16 fixture. FFmpeg may be used for FLAC."""
import struct
import wave
from pathlib import Path

here = Path(__file__).parent
samples = (0, 16384, -16384, 8192, -8192, 1, -1, 0)
with wave.open(str(here / "fixture.wav"), "wb") as out:
    out.setparams((1, 2, 48000, len(samples), "NONE", "not compressed"))
    out.writeframes(struct.pack(f"<{len(samples)}h", *samples))
