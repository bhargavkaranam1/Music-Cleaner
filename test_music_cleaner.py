"""Self-check with generated audio. Run: python test_music_cleaner.py"""
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np
from mutagen.flac import FLAC, Picture
from mutagen.id3 import ID3

import music_cleaner as mc


def ffmpeg(*args, data=None):
    subprocess.run([mc.FFMPEG[0], "-v", "error", "-y", *map(str, args)], input=data, check=True)


def make_flac(path, seconds=20):
    """Stereo noise whose treble fades gently, like a real recording."""
    n = 44100 * seconds
    shape = np.fft.rfft(np.random.default_rng(1).normal(size=(2, n)))
    shape *= 10 ** (-np.fft.rfftfreq(n, 1 / 44100) / 1000 * 2.5 / 20)
    audio = np.fft.irfft(shape)
    ffmpeg("-f", "f32le", "-ar", 44100, "-ac", 2, "-i", "-", "-sample_fmt", "s16", path,
           data=(audio.T / abs(audio).max() * 0.7).astype(np.float32).tobytes())


def refuses(path):
    before = sorted(path.parent.iterdir())
    try:
        mc.convert(path)
    except Exception:
        assert sorted(path.parent.iterdir()) == before, "a refused file must leave nothing behind"
        return True
    return False


with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    real = root / "real.flac"
    make_flac(real)
    assert mc.analyse(real)[0] == mc.ORIGINAL, mc.analyse(real)
    for kbps, rate, expected in ((128, 44100, mc.FAKE), (192, 44100, mc.FAKE), (256, 96000, mc.FAKE), (320, 44100, mc.FAKE)):
        ffmpeg("-i", real, "-b:a", f"{kbps}k", root / "t.mp3")
        ffmpeg("-i", root / "t.mp3", "-ar", rate, root / f"{kbps}.flac")
        assert mc.analyse(root / f"{kbps}.flac")[0] == expected, (kbps, mc.analyse(root / f"{kbps}.flac"))

    for name, codec in (("v0.mp3", ("-q:a", 0)), ("aac.m4a", ("-c:a", "aac", "-b:a", "256k"))):
        ffmpeg("-i", real, *codec, root / name)
        # trimmed and quieter, so the codec's blocks no longer start at sample 0
        ffmpeg("-i", root / name, "-af", "atrim=start_sample=12345,volume=-2dB", root / f"{name}.flac")
        verdict = mc.analyse(root / f"{name}.flac")
        assert verdict[0] == mc.FAKE and "pattern" in verdict[1], (name, verdict)
    ffmpeg("-f", "lavfi", "-i", "anullsrc=d=20", root / "silence.flac")
    assert mc.analyse(root / "silence.flac")[0] == mc.CHECK

    song = root / "sub" / "Sóng 100%.flac"
    song.parent.mkdir()
    (root / "128.flac").rename(song)
    f = FLAC(song)
    f.delete()
    f["title"], f["artist"], f["date"] = "Tïtle", ["A", "B"], "sometime in 1999"
    f["tracknumber"], f["tracktotal"], f["discnumber"] = "3", "12", "1/2"
    f["lyrics"], f["comment"], f["my custom"] = "one\ntwo", "", ["x", "y"]
    f["label"], f["organization"] = "L", "O"
    for data in (b"front", b"other"):
        pic = Picture()
        pic.type, pic.mime, pic.data = 3, "image/png", data
        f.add_picture(pic)
    f.save()

    damaged = root / "damaged.flac"
    damaged.write_bytes(song.read_bytes()[: song.stat().st_size // 2])
    assert refuses(damaged)
    (root / "192.mp3").write_bytes(b"mine")
    assert refuses(root / "192.flac") and (root / "192.mp3").read_bytes() == b"mine"

    library = root / "library"
    assert mc.add_to_library(song, root, library) and song.exists() and not song.with_suffix(".mp3").exists()
    copy = library / "sub" / "Sóng 100%.mp3"
    assert ID3(copy)["TIT2"].text == ["Tïtle"] and not mc.add_to_library(song, root, library)
    other = root / "other" / "sub" / song.name
    other.parent.mkdir(parents=True)
    ffmpeg("-i", song, "-vn", "-t", 5, other)
    try:
        mc.add_to_library(other, root / "other", library)
        raise AssertionError("a different song with a taken name must be reported, not skipped")
    except FileExistsError:
        pass

    tags = ID3(mc.convert(song))
    assert tags["TIT2"].text == ["Tïtle"] and tags["TPE1"].text == ["A", "B"]
    assert tags["TXXX:DATE"].text == ["sometime in 1999"], "a date ID3 cannot hold is kept as text"
    assert tags["TRCK"].text == ["3/12"] and tags["TPOS"].text == ["1/2"]
    assert tags.getall("USLT")[0].text == "one\ntwo" and tags["TXXX:MY CUSTOM"].text == ["x", "y"]
    assert tags["TPUB"].text == ["L"] and tags["TXXX:ORGANIZATION"].text == ["O"]
    assert [p.data for p in tags.getall("APIC")] == [b"front", b"other"]

    if sys.platform == "win32":
        assert mc.has_bin(root) and not mc.has_bin(Path("//localhost/C$/x.flac")), "network drives have no bin"

    def no_bin(_):
        raise OSError("no bin")

    mc.send2trash = no_bin
    mc.remove(song, root)
    assert not song.exists() and (root / mc.REMOVED / "sub" / song.name).exists()
    copy.unlink()
    assert mc.add_to_library(song, root, library) and copy.read_bytes() == song.with_suffix(".mp3").read_bytes()
    copy.unlink()

    def disk_full(_, target):
        Path(target).write_bytes(b"half")
        raise OSError("disk full")

    mc.shutil.copy2 = disk_full
    try:
        mc.add_to_library(song, root, library)
        raise AssertionError("a failed copy must be reported")
    except OSError:
        assert not list(copy.parent.iterdir()), "a failed copy must leave nothing behind"
    assert not any(mc.REMOVED in p.parts for p in mc.find_flacs(root)), "removed fakes must not be scanned again"
print("ok")
