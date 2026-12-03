"""Writes the silent sound that replaces Elden Ring's title music (sd/wem/48/485927883.wem, the one
file Wwise streams at the title menu; found with the mod's wwiselog), so the mod can play Halo 2's
menu music there instead. One second of 48 kHz stereo silence as a Wwise-style PCM .wem. Not a game
file: generated, safe to ship.

usage: python make_silent_wem.py <package dir>
"""
import os
import struct
import sys

out = os.path.join(sys.argv[1], "sd", "wem", "48", "485927883.wem")
os.makedirs(os.path.dirname(out), exist_ok=True)
rate, channels = 48000, 2
data = bytes(rate * channels * 2)
# fmt: WAVE_FORMAT_EXTENSIBLE as Wwise writes it: 16-bit, then valid bits and its channel config
# (2 channels | standard layout << 8 | front left + right << 12).
fmt = struct.pack("<HHIIHHHHI", 0xFFFE, channels, rate, rate * channels * 2, channels * 2, 16, 6, 16, 2 | 1 << 8 | 3 << 12)
body = b"WAVE" + b"fmt " + struct.pack("<I", len(fmt)) + fmt + b"data" + struct.pack("<I", len(data)) + data
open(out, "wb").write(b"RIFF" + struct.pack("<I", len(body)) + body)
print(out, os.path.getsize(out), "bytes")
