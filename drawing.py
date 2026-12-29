"""Small shapes and the spectrogram, drawn with numpy so the window needs no image library."""
import struct
import zlib

import numpy as np


def rgb(color):
    return np.array([int(color[i : i + 2], 16) for i in (1, 3, 5)], float)


def png(pixels):
    """Encode an array of height x width x 4 (RGBA, 0-255) as PNG bytes for tk.PhotoImage."""
    pixels = np.clip(pixels, 0, 255).astype(np.uint8)
    height, width = pixels.shape[:2]
    rows = np.insert(pixels.reshape(height, -1), 0, 0, axis=1).tobytes()

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows, 1)) + chunk(b"IEND", b""))


def rounded(width, height, radius, fill, border=None, line=1):
    """A rounded rectangle with smooth edges. fill=None leaves only the border."""
    y, x = np.mgrid[:height, :width] + 0.5
    qx, qy = abs(x - width / 2) - width / 2 + radius, abs(y - height / 2) - height / 2 + radius
    distance = np.hypot(np.maximum(qx, 0), np.maximum(qy, 0)) + np.minimum(np.maximum(qx, qy), 0) - radius
    outer, inner = np.clip(0.5 - distance, 0, 1), np.clip(0.5 - distance - line, 0, 1)
    edge = border or fill
    image = np.zeros((height, width, 4))
    if fill:
        image[..., :3] = rgb(edge) * (1 - inner[..., None]) + rgb(fill) * inner[..., None]
        image[..., 3] = outer * 255
    elif edge:
        image[..., :3] = rgb(edge)
        image[..., 3] = (outer - inner) * 255
    return image


def check_mark(image, color, line):
    """Draw a tick over a square image."""
    size = len(image)
    y, x = (np.mgrid[:size, :size] + 0.5) / size
    distance = np.full((size, size), 9.0)
    for (ax, ay), (bx, by) in (((0.27, 0.52), (0.44, 0.68)), ((0.44, 0.68), (0.74, 0.34))):
        t = np.clip(((x - ax) * (bx - ax) + (y - ay) * (by - ay)) / ((bx - ax) ** 2 + (by - ay) ** 2), 0, 1)
        distance = np.minimum(distance, np.hypot(x - ax - t * (bx - ax), y - ay - t * (by - ay)))
    cover = np.clip(line / 2 - distance * size + 0.5, 0, 1)[..., None]
    image[..., :3] = image[..., :3] * (1 - cover) + rgb(color) * cover
    return image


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
