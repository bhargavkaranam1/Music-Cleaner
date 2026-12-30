"""Find FLACs that were made from MP3s, convert them to MP3 with their tags, and bin the fake FLAC."""
import ctypes
import os
import shutil
import subprocess
import sys
from pathlib import Path

os.environ.setdefault("OPENBLAS_NUM_THREADS", "1")  # files already run in parallel; must precede numpy

import imageio_ffmpeg
import numpy as np
from mutagen import File, id3
from mutagen.flac import FLAC
from mutagen.mp3 import MP3
from send2trash import send2trash

from codec_traces import find_codec

FAKE, CHECK, ORIGINAL, ERROR = "Likely fake", "Check", "Looks original", "Error"
REMOVED = "Removed fakes"
WORKERS = min(4, os.cpu_count() or 1)
FFMPEG = [imageio_ffmpeg.get_ffmpeg_exe(), "-v", "error", "-nostdin", "-xerror", "-threads", "1"]
NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)

FRAMES = {
    "TITLE": "TIT2", "ARTIST": "TPE1", "ALBUM": "TALB", "ALBUMARTIST": "TPE2", "ALBUM ARTIST": "TPE2",
    "COMPOSER": "TCOM", "GENRE": "TCON", "DATE": "TDRC", "TRACKNUMBER": "TRCK", "DISCNUMBER": "TPOS",
    "COPYRIGHT": "TCOP", "ISRC": "TSRC", "LABEL": "TPUB", "ORGANIZATION": "TPUB", "BPM": "TBPM",
    "CONDUCTOR": "TPE3", "LYRICIST": "TEXT", "COMPILATION": "TCMP", "TITLESORT": "TSOT",
    "ARTISTSORT": "TSOP", "ALBUMSORT": "TSOA", "ALBUMARTISTSORT": "TSO2",
    "COMMENT": "COMM", "LYRICS": "USLT", "UNSYNCEDLYRICS": "USLT",
}


def find_flacs(root):
    for folder, dirs, files in os.walk(root):
        dirs[:] = [d for d in dirs if d != REMOVED]
        for name in files:
            # macOS leaves "._song.flac" stubs on non-Mac drives; they hold no audio
            if name.lower().endswith(".flac") and not name.startswith("._"):
                yield Path(folder, name)


def analyse(path):
    """Return (verdict, reason). Only the codec pattern proves a fake; the treble test just asks for a closer look."""
    verdict, reason = check_treble(read_slices(path))
    info = FLAC(path).info
    # an MP3 or AAC file may have been resampled on its way to FLAC, so look at both of their usual rates
    for rate in {44100, info.sample_rate if info.sample_rate == 44100 else 48000}:
        cmd = [*FFMPEG, "-ss", str(max(0, info.length / 2 - 30)), "-t", "60", "-i", str(path), "-map", "0:a:0",
               "-ac", "2", "-ar", str(rate), "-f", "f32le", "-"]
        audio = subprocess.run(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, check=True,
                               creationflags=NO_WINDOW).stdout
        if codec := find_codec(np.frombuffer(audio, np.float32).reshape(-1, 2)):
            return FAKE, f"{codec} encoding pattern found"
    return verdict, reason


def read_slices(path):
    """Return the song's spectrogram in dB (time slices x frequency bins) and its sample rate."""
    info = FLAC(path).info
    n = 8192 * max(1, round(info.sample_rate / 44100))
    step = max(1, info.total_samples // n // 1500)  # about 1500 slices describe a track of any length
    window = np.hanning(n).astype(np.float32)
    slices = []
    cmd = [*FFMPEG, "-i", str(path), "-map", "0:a:0", "-ac", "1", "-f", "f32le", "-"]
    with subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                          creationflags=NO_WINDOW) as p:
        i = 0
        while len(block := p.stdout.read(n * 4)) == n * 4:
            if i % step == 0:
                power = np.abs(np.fft.rfft(np.frombuffer(block, np.float32) * window)) ** 2 / n**2
                slices.append(10 * np.log10(power + 1e-16).astype(np.float32))
            i += 1
    if p.returncode:
        raise ValueError("The audio is damaged and could not be read to the end")
    return np.array(slices), info.sample_rate


def treble_edge(db, rate):
    """Return (kHz where the treble stops sharply or None, whether there is any treble), or None if unjudgeable."""
    if rate < 44100 or len(db) < 10:
        return None
    per_hz = 2 * (db.shape[1] - 1) / rate
    loudness = db[:, 10 : db.shape[1] // 4].mean(axis=1)
    spectrum = np.percentile(db[loudness >= np.median(loudness)], 90, axis=0)

    def level(low, high):
        return np.median(spectrum[int(low * per_hz) : int(high * per_hz)])

    # Many genuine masters are cut too, mostly above 20.3 kHz, so this never proves a fake
    drop, cutoff = max((level(f - 500, f - 100) - level(f + 300, f + 700), f) for f in range(10000, 20900, 50))
    silent = level(15000, 16000) < min(-90, level(20900, 21400) + 6)  # quiet as well as flat: only background noise
    return cutoff / 1000 if drop >= 8 and cutoff <= 20300 else None, not silent


def check_treble(slices):
    """MP3 encoders cut the treble off like a cliff; real recordings fade out."""
    edge = treble_edge(*slices)
    if edge is None:
        return CHECK, "Too short or sample rate too low to judge"
    cutoff, has_treble = edge
    if cutoff:
        return CHECK, f"Treble stops at {cutoff:.1f} kHz, but no MP3 or AAC pattern"
    if not has_treble:
        return CHECK, "Too little treble to judge"
    return ORIGINAL, "No MP3 or AAC traces found"


def build_id3(flac):
    """Every FLAC tag goes to its standard ID3 frame, or to a TXXX frame when it would not fit unchanged."""
    try:
        tags = id3.ID3(flac.filename)  # some downloaders also put an ID3 block in front of the FLAC
    except id3.ID3NoHeaderError:
        tags = id3.ID3()
    source = {}
    for key, value in flac.tags or []:
        if value:
            source.setdefault(key.upper(), []).append(value)

    for number, totals in (("TRACKNUMBER", ("TRACKTOTAL", "TOTALTRACKS")), ("DISCNUMBER", ("DISCTOTAL", "TOTALDISCS"))):
        for total in totals:
            if len(source.get(number, [])) == len(source.get(total, [])) == 1 and "/" not in source[number][0]:
                source[number] = [f"{source[number][0]}/{source.pop(total)[0]}"]

    used = set()
    for key, values in source.items():
        name = FRAMES.get(key)
        if name and name not in used:
            text = values[0] if name == "USLT" else values
            extra = {"lang": "XXX", "desc": ""} if name in ("USLT", "COMM") else {}
            frame = getattr(id3, name)(encoding=3, text=text, **extra)
            kept = [frame.text] if name == "USLT" else [str(t) for t in frame.text]
            if kept == values:
                tags.setall(name, [frame])
                used.add(name)
                continue
        tags.add(id3.TXXX(encoding=3, desc=key, text=values))

    for pic in flac.pictures:
        frame = id3.APIC(encoding=3, mime=pic.mime, type=pic.type, desc=pic.desc, data=pic.data)
        while frame.HashKey in tags:  # ID3 needs a different description for each picture
            frame.desc += " "
        tags.add(frame)
    return tags


def convert(path, library_mp3=None):
    """Write a checked MP3 next to the FLAC, or to library_mp3. Raises, and leaves no MP3, unless audio and tags are complete."""
    path = Path(path)
    mp3 = library_mp3 or path.with_suffix(".mp3")
    part = mp3.with_name(mp3.stem + ".partial")
    taken = f"{mp3.name} already exists, so nothing was changed"
    if mp3.exists():
        raise FileExistsError(taken)
    flac = FLAC(path)
    if flac.cuesheet and not library_mp3:  # a library copy loses nothing, the FLAC stays
        raise ValueError("Has an embedded cue sheet, which MP3 cannot store")
    tags = build_id3(flac)
    try:
        run = subprocess.run(
            [*FFMPEG, "-y", "-i", str(path), "-map", "0:a:0", "-map_metadata", "-1",
             "-c:a", "libmp3lame", "-b:a", "320k", "-id3v2_version", "0", "-f", "mp3", str(part)],
            stdin=subprocess.DEVNULL, capture_output=True, text=True, errors="replace", creationflags=NO_WINDOW)
        if run.returncode:
            raise ValueError(f"Conversion failed: {run.stderr.strip()[-200:]}")
        tags.save(part)
        made = MP3(part)
        if abs(made.info.length - flac.info.length) > 0.5:
            raise ValueError("The MP3 came out a different length")
        if {k: repr(v) for k, v in made.tags.items()} != {k: repr(v) for k, v in tags.items()}:
            raise ValueError("Some tags did not survive the conversion")
        shutil.copystat(path, part)
        if mp3.exists():
            raise FileExistsError(taken)
        part.rename(mp3)
        if sys.platform == "win32":  # Explorer can miss the rename on exFAT drives and keep showing ".partial"
            ctypes.windll.shell32.SHChangeNotify(0x1000, 0x0005, ctypes.c_wchar_p(str(mp3.parent)), None)  # UPDATEDIR, PATHW
    finally:
        part.unlink(missing_ok=True)
    return mp3


def add_to_library(path, root, library):
    """Put an MP3 of the song in the same subfolder of the library; the music folder is only read. False if already there."""
    mp3 = (library / path.relative_to(root)).with_suffix(".mp3")
    source = path if path.exists() else path.with_suffix(".mp3")  # its FLAC may already be replaced by an MP3
    if mp3.exists():
        # shortcut: a different song of the same length passes for the same one, compare tags if that ever matters
        if abs(MP3(mp3).info.length - File(source).info.length) > 0.5:
            raise FileExistsError(f"A different song is already there as {mp3.name}")
        return False
    mp3.parent.mkdir(parents=True, exist_ok=True)
    if source == path:
        convert(path, mp3)
        return True
    part = mp3.with_name(mp3.stem + ".partial")
    try:
        shutil.copy2(source, part)
        part.rename(mp3)
    finally:
        part.unlink(missing_ok=True)
    return True


def has_bin(path):
    """Windows silently deletes for good on network and USB-stick drives, so only trust the bin on fixed ones."""
    # shortcut: does not see a Recycle Bin the user switched off, check NukeOnDelete if that ever matters
    return sys.platform != "win32" or ctypes.windll.kernel32.GetDriveTypeW(path.anchor) == 3


def remove(path, root):
    """Recycle Bin/Trash, or the 'Removed fakes' folder on drives without one. Returns where it went."""
    path, root = Path(path), Path(root)
    if has_bin(path):
        try:
            send2trash(str(path))
        except Exception:  # each OS raises its own types; the folder below is the answer to all of them
            pass
        if not path.exists():
            return "bin"
    target = root / REMOVED / path.relative_to(root)
    target.parent.mkdir(parents=True, exist_ok=True)
    count = 1
    while target.exists():
        count += 1
        target = target.with_name(f"{path.stem} ({count}){path.suffix}")
    shutil.move(path, target)
    return f"'{REMOVED}' folder"


def clean(path, root):
    mp3 = convert(path)
    try:
        return f"Converted to {mp3.name}; FLAC moved to {remove(path, root)}"
    except OSError as e:
        raise OSError(f"MP3 was made, but the FLAC could not be removed: {e}") from e
