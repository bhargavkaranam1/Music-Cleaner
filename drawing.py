"""The spectrogram, drawn with numpy so the app needs no image library."""
import struct
import zlib

import numpy as np


def rgb(color):
    return np.array([int(color[i : i + 2], 16) for i in (1, 3, 5)], float)


def png(pixels):
    """Encode an array of height x width x 4 (RGBA, 0-255) as PNG bytes."""
    pixels = np.clip(pixels, 0, 255).astype(np.uint8)
    height, width = pixels.shape[:2]
    rows = np.insert(pixels.reshape(height, -1), 0, 0, axis=1).tobytes()

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows, 1)) + chunk(b"IEND", b""))


# quiet to loud: black, deep teal, teal, amber, cream
HEAT = np.array([rgb(c) for c in ("#0b0c0d", "#0f2f36", "#1f7a74", "#d9932f", "#ffedc9")])
QUIET, LOUD = -118, -42


def spectrogram(db, rate, top_hz, width, height):
    """Draw time across and frequency up, from 0 to top_hz."""
    def shrink(values, edges):  # average everything that lands on one pixel
        starts = np.minimum(edges[:-1].astype(int), len(values) - 1)
        ends = np.clip(np.ceil(edges[1:]).astype(int), starts + 1, len(values))
        total = np.concatenate([np.zeros((1, values.shape[1])), np.cumsum(values, axis=0, dtype=float)])
        return (total[ends] - total[starts]) / (ends - starts)[:, None]

    bins = top_hz * 2 * (db.shape[1] - 1) / rate
    small = shrink(shrink(db, np.linspace(0, len(db), width + 1)).T, np.linspace(0, bins, height + 1))[::-1]
    heat = np.clip((small - QUIET) / (LOUD - QUIET), 0, 1) * (len(HEAT) - 1)
    image = np.full((height, width, 4), 255.0)
    for channel in range(3):
        image[..., channel] = np.interp(heat, range(len(HEAT)), HEAT[:, channel])
    return image
