"""Detect audio that was once MP3 or AAC, even when no treble was cut off.

Both codecs work in fixed blocks and round many treble values to zero. Re-analysing the audio with the codec's
own filters shows those zeros only when the blocks line up exactly, so a fake dips at one block position.
"""
import numpy as np

# First half of the MPEG-1 audio window (ISO 11172-3), scaled by 65536, with the standard's sign flips
MPEG_WINDOW = [
    0, -1, -1, -1, -1, -1, -1, -2, -2, -2, -2, -3, -3, -4, -4, -5, -5, -6, -7, -7, -8, -9, -10, -11, -13,
    -14, -16, -17, -19, -21, -24, -26, -29, -31, -35, -38, -41, -45, -49, -53, -58, -63, -68, -73, -79, -85,
    -91, -97, -104, -111, -117, -125, -132, -139, -147, -154, -161, -169, -176, -183, -190, -196, -202,
    -208, 213, 218, 222, 225, 227, 228, 228, 227, 224, 221, 215, 208, 200, 189, 177, 163, 146, 127, 106, 83,
    57, 29, -2, -36, -72, -111, -153, -197, -244, -294, -347, -401, -459, -519, -581, -645, -711, -779,
    -848, -919, -991, -1064, -1137, -1210, -1283, -1356, -1428, -1498, -1567, -1634, -1698, -1759, -1817,
    -1870, -1919, -1962, -2001, -2032, -2057, -2075, -2085, -2087, -2080, -2063, 2037, 2000, 1952, 1893,
    1822, 1739, 1644, 1535, 1414, 1280, 1131, 970, 794, 605, 402, 185, -45, -288, -545, -814, -1095, -1388,
    -1692, -2006, -2330, -2663, -3004, -3351, -3705, -4063, -4425, -4788, -5153, -5517, -5879, -6237, -6589,
    -6935, -7271, -7597, -7910, -8209, -8491, -8755, -8998, -9219, -9416, -9585, -9727, -9838, -9916, -9959,
    -9966, -9935, -9863, -9750, -9592, -9389, -9139, -8840, -8492, -8092, -7640, -7134, 6574, 5959, 5288,
    4561, 3776, 2935, 2037, 1082, 70, -998, -2122, -3300, -4533, -5818, -7154, -8540, -9975, -11455, -12980,
    -14548, -16155, -17799, -19478, -21189, -22929, -24694, -26482, -28289, -30112, -31947, -33791, -35640,
    -37489, -39336, -41176, -43006, -44821, -46617, -48390, -50137, -51853, -53534, -55178, -56778, -58333,
    -59838, -61289, -62684, -64019, -65290, -66494, -67629, -68692, -69679, -70590, -71420, -72169, -72835,
    -73415, -73908, -74313, -74630, -74856, -74992, 75038,
]


def mp3_filters(bands=range(16, 27)):
    """One column per MP3 long-block coefficient in these of the 32 subbands (11-18.6 kHz at 44.1 kHz)."""
    half = [0, MPEG_WINDOW[1]]
    for v in MPEG_WINDOW[2:]:  # undo the sign flips: the real curve is smooth
        expected = 2 * half[-1] - half[-2]
        half.append(v if abs(v - expected) <= abs(v + expected) else -v)
    lowpass = np.array(half + half[1:256][::-1], float)

    length = 512 + 35 * 32
    window = np.sin(np.pi / 36 * (np.arange(36) + 0.5))
    raw = {}
    for band in range(bands[0] - 1, bands[-1] + 2):
        subband = (lowpass * np.cos((2 * band + 1) * np.pi / 64 * (np.arange(512) - 16)))[::-1]
        for k in range(18):
            column = raw[band, k] = np.zeros(length)
            for i in range(36):
                flip = -1 if i & 1 and band & 1 else 1
                column[i * 32 : i * 32 + 512] += (
                    flip * window[i] * np.cos(np.pi / 72 * (2 * i + 19) * (2 * k + 1)) * subband)

    # alias reduction: MP3 mixes the 8 coefficients on each side of a subband edge
    c = np.array([-0.6, -0.535, -0.33, -0.185, -0.095, -0.041, -0.0142, -0.0037])
    cs, ca = 1 / np.sqrt(1 + c**2), c / np.sqrt(1 + c**2)
    columns = []
    for band in bands:
        for k in range(18):
            column = raw[band, k]
            if k < 8:
                column = column * cs[k] - raw[band - 1, 17 - k] * ca[k]
            elif k >= 10:
                column = column * cs[17 - k] + raw[band + 1, 17 - k] * ca[17 - k]
            columns.append(column / np.linalg.norm(column))
    return np.array(columns, np.float32).T


def aac_filters(rising):
    """One column per third AAC long-block coefficient from 10 to 19 kHz, for a window with this rising half."""
    window = np.concatenate([rising, rising[::-1]])[:, None]
    n, k = np.arange(2048)[:, None], np.arange(480, 900, 3)
    return (window * np.cos(np.pi / 1024 * (n + 512.5) * (k + 0.5)) / np.sqrt(512)).astype(np.float32)


_kaiser = np.cumsum(np.kaiser(1025, np.pi * 4))
CODECS = (  # name, filters, block size. AAC encoders choose between two window shapes.
    ("MP3", mp3_filters(), 576),
    ("AAC", aac_filters(np.sin(np.pi / 2048 * (np.arange(1024) + 0.5))), 1024),
    ("AAC", aac_filters(np.sqrt(_kaiser[:1024] / _kaiser[-1])), 1024),
)


def block_score(stereo, filters, block, groups=4, frames=24):
    """Return (how far the best block position stands out, whether all groups of frames agree on it)."""
    length = len(filters)
    starts = np.linspace(0, (len(stereo) - length) // block - 2, groups * frames * 2).astype(int) * block
    energy = np.array([np.mean(stereo[s : s + length] ** 2) for s in starts])
    starts = np.sort(starts[np.argsort(-energy)[: groups * frames]])  # treble is clearest in the louder half

    profiles = np.zeros((groups, block))
    for channel in (stereo.mean(axis=1), stereo[:, 0]):
        for i, s in enumerate(starts):
            blocks = np.lib.stride_tricks.sliding_window_view(channel[s : s + length + block - 1], length)
            profiles[i // frames] += np.log10((blocks @ filters) ** 2 + 1e-13).mean(axis=1)

    around = np.lib.stride_tricks.sliding_window_view(np.pad(profiles, ((0, 0), (12, 12)), mode="wrap"), 25, axis=1)
    dips = np.median(around, axis=2) - profiles
    total = dips.sum(axis=0)
    best = total.argmax()
    apart = abs(dips.argmax(axis=1) - best)
    agree = np.all(np.minimum(apart, block - apart) <= 1)
    if total[best] / (groups * frames * 2) < 0.01:  # under 0.1 dB is rounding noise, e.g. in digital silence
        return 0.0, False
    return float(total[best] / (np.median(abs(total)) * 1.4826 + 1e-9)), bool(agree)


def find_codec(stereo):
    """Return "MP3", "AAC" or None. Measured: genuine audio scores up to 6.4, the weakest real fake 13."""
    if len(stereo) < 44100 * 8:
        return None
    for name, filters, block in CODECS:
        score, agree = block_score(stereo, filters, block)
        if score >= 10 and agree:
            return name
    return None
