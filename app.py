"""The Music Cleaner window. This side owns the songs and every change to a file; ui.html draws them."""
import base64
import ctypes
import queue
import shutil
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path
from types import SimpleNamespace

import music_cleaner as mc  # first: it limits numpy's threads before numpy loads
import webview
from mutagen.flac import FLAC

import drawing

WAITING, CONVERTED, KEPT, DELETED = "Waiting", "Converted", "Kept", "Deleted"
REPLACEABLE = (mc.FAKE, mc.CHECK)  # converting many bins their FLACs, so it never touches a ticked original
GONE = (CONVERTED, DELETED)


def files(count):
    return f"{count} song" if count == 1 else f"{count} songs"


def describe(path):
    """What the list shows about a song. A damaged file still gets its name."""
    about = {"title": path.stem, "artist": "", "album": "", "length": 0, "meta": ""}
    try:
        flac = FLAC(path)
    except Exception:
        return about
    for key in ("title", "artist", "album"):
        about[key] = ", ".join((flac.tags or {}).get(key, [])) or about[key]
    info = flac.info
    about["length"] = info.length
    about["meta"] = f"{info.sample_rate / 1000:g} kHz, {info.bits_per_sample}-bit, {path.stat().st_size / 1e6:.1f} MB"
    return about


def draw(db, rate, width, height):
    """The spectrum as the page wants it."""
    if len(db) < 2:
        raise ValueError("Too short to draw")
    edge, top = mc.treble_edge(db, rate), min(rate / 2000, 24)
    image = drawing.png(drawing.spectrogram(db, rate, top * 1000, width, height))
    return {"image": f"data:image/png;base64,{base64.b64encode(image).decode()}", "top": top, "cutoff": edge and edge[0]}


class Api:
    """What the page can call. Names starting with _ stay out of its reach."""

    def __init__(self):
        self._songs, self._root, self._busy = {}, None, False  # busy: a scan, a Convert of many or the library is running
        self._held, self._lock = set(), threading.Lock()  # songs a job has in its hands right now
        self._events, self._stop = queue.Queue(), threading.Event()

    def events(self):
        """Everything that happened since the page last asked."""
        found = []
        while not self._events.empty():
            found.append(self._events.get())
        return found

    def _tell(self, kind, **data):
        self._events.put({"kind": kind, **data})

    def _tell_song(self, key, **data):
        song = self._songs[key]
        folder = str(song.path.parent.relative_to(self._root))
        self._tell("song", id=key, file=song.path.name, folder=self._root.name or str(self._root) if folder == "." else folder,
                   verdict=song.verdict, reason=song.reason, problem=song.problem, **song.about, **data)

    def _pick(self):
        chosen = webview.windows[0].create_file_dialog(webview.FileDialog.FOLDER)
        return Path(chosen[0]) if chosen else None

    # Scan

    def choose(self):
        if not self._busy and not self._held and (folder := self._pick()):
            self._scan(folder)

    def _scan(self, root):
        self._songs, self._root = {}, root
        self._tell("scan", name=root.name or str(root), path=str(root))

        def find():
            """List every song at once; the verdicts follow one by one."""
            for key, path in enumerate(mc.find_flacs(root)):
                if self._stop.is_set():
                    break
                self._songs[key] = SimpleNamespace(path=path, verdict=WAITING, reason="", problem="", about=describe(path))
                self._tell_song(key)
            return list(self._songs)

        def scanned(key, result, error):
            song = self._songs[key]
            song.verdict, song.reason = result or (mc.ERROR, str(error).replace(repr(str(song.path)), "This"))
            self._tell_song(key, new=True)

        self._start("Scanning", find, mc.analyse, scanned, lambda: f"Scanned {files(len(self._songs))}, nothing has been changed")

    # Review

    def cover(self, key):
        """The song's own front cover as an image address, or None."""
        try:
            pictures = FLAC(self._songs[key].path).pictures
        except Exception:
            return None
        front = next((p for p in pictures if p.type == 3), pictures[0] if pictures else None)
        if front is None or not front.mime.startswith("image/"):
            return None
        return f"data:{front.mime};base64,{base64.b64encode(front.data).decode()}"

    def spectrum(self, key, width, height):
        song = self._songs[key]
        if song.verdict in GONE:
            return {"error": "The FLAC is no longer in this folder"}
        try:
            return draw(*mc.read_slices(song.path), min(int(width), 4000), min(int(height), 4000))
        except Exception as e:
            return {"error": f"No spectrum. {str(e).replace(repr(str(song.path)), 'This')}"}

    # Decide

    def _settle(self, key, verdict, reason):
        song = self._songs[key]
        song.verdict, song.reason, song.problem = verdict, reason, ""
        self._tell_song(key)

    def _claim(self, keys):
        """Take the songs that are judged and in no other job's hands. Give each back through _held."""
        with self._lock:
            keys = [key for key in keys if key not in self._held and self._songs[key].verdict != WAITING]
            self._held.update(keys)
        return keys

    def keep(self, keys):
        keys = self._claim(keys)
        for key in keys:
            self._settle(key, KEPT, "You chose to keep this FLAC")
            self._held.discard(key)
        self._tell("done", alone=True, status=f"Kept {files(len(keys))}, nothing has been changed", failed=[])

    def convert_ticked(self, keys):
        self._convert([key for key in keys if self._songs[key].verdict in REPLACEABLE])

    def convert_one(self, key):
        """The page asks first when the song looks original."""
        self._convert([key], alone=True)

    def _convert(self, keys, alone=False):
        root = self._root
        self._act("Converting", keys, lambda path: mc.clean(path, root), CONVERTED, alone)

    def delete(self, key):
        root = self._root
        self._act("Deleting", [key], lambda path: f"FLAC moved to {mc.remove(path, root)}, no MP3 made", DELETED, True)

    def _act(self, doing, keys, job, verdict, alone):
        keys, count = [key for key in keys if self._songs[key].verdict not in GONE], {False: 0, True: 0}

        def finished(key, result, error):
            count[bool(error)] += 1
            self._settle(key, mc.ERROR if error else verdict, str(error) if error else result)

        self._start(doing, lambda: self._claim(keys), job, finished, lambda: f"{verdict} {files(count[False])}" + (
            f", {count[True]} failed, see Errors" if count[True] else ""), alone=alone)

    def library(self, keys):
        """Add songs to an MP3 library. Returns what is wrong with the chosen folder, if anything."""
        if self._busy or not (library := self._pick()):
            return None
        root = self._root
        if library.resolve() == root.resolve():
            return "Choose a different folder from the one you scanned."
        added, there, failed = [], [], []

        def finished(key, new, error):
            self._songs[key].problem = f"Not added to the MP3 library: {error}" if error else ""
            (failed if error else added if new else there).append(key)
            self._tell_song(key)

        def status():
            return (f"Added {files(len(added))} to {library.name or library}" + (f", {len(there)} already there" if there else "")
                    + (f", {len(failed)} failed and still ticked" if failed else ""))

        self._start("Adding to MP3 library", lambda: self._claim(keys), lambda path: mc.add_to_library(path, root, library), finished, status, failed)
        return None

    # Background work

    def _start(self, doing, choose_songs, job, on_result, status, failed=(), alone=False):
        """Run job on the path of every song that choose_songs() gives. The page hears about it through events().
        Only one big job runs at a time. One song on its own (alone) can be dealt with beside it."""
        if not alone:
            with self._lock:
                if self._busy:
                    return
                self._busy = True
            self._tell("progress", doing=doing, count=0, total=0)

        def work():
            keys = choose_songs()

            def run(key):
                if self._stop.is_set():
                    return None
                self._tell("working", id=key)
                return job(self._songs[key].path)

            with ThreadPoolExecutor(mc.WORKERS) as pool:
                jobs = {pool.submit(run, key): key for key in keys}
                for count, done in enumerate(as_completed(jobs), 1):
                    if self._stop.is_set():  # files already being converted finish first; the rest are left alone
                        continue
                    error = done.exception()
                    on_result(jobs[done], None if error else done.result(), error)
                    self._held.discard(jobs[done])
                    if not alone:
                        self._tell("progress", doing=doing, count=count, total=len(keys))
            if not alone:
                self._busy = False
            self._tell("done", alone=alone, status=status(), failed=list(failed))

        threading.Thread(target=work).start()


def self_test(song):
    """Prove that a packaged app can scan, convert and bin. Works on a copy and writes the outcome next to the song."""
    with tempfile.TemporaryDirectory() as folder:
        copy = Path(shutil.copy(song, Path(folder, "Music Cleaner self-test.flac")))
        try:
            outcome = f"ok: {mc.analyse(copy)[0]}; {mc.clean(copy, folder)}"
        except Exception as e:
            outcome = f"failed: {e!r}"
    return outcome


def open_window(api, **options):
    page = Path(__file__).with_name("ui.html").read_text(encoding="utf8")
    window = webview.create_window("Music Cleaner", html=page, js_api=api, width=1320, height=840, min_size=(1180, 700),
                                   background_color="#0b0b0c", **options)

    def check_browser(renderer):
        if renderer == "mshtml":  # the old Internet Explorer engine cannot draw the page
            ctypes.windll.user32.MessageBoxW(None, "Music Cleaner needs Microsoft Edge WebView2. Install it from Microsoft's "
                                             "website, then open Music Cleaner again.", "Music Cleaner", 0x40)
            return False

    def dark_title_bar():
        if sys.platform == "win32":
            handle = window.native.Handle.ToInt32()
            for attribute, value in ((20, 1), (35, 0x0C0B0B)):  # dark buttons, then the page's own black (Windows 11)
                ctypes.windll.dwmapi.DwmSetWindowAttribute(handle, attribute, ctypes.byref(ctypes.c_int(value)), 4)

    window.events.initialized += check_browser
    window.events.before_show += dark_title_bar
    window.events.closed += api._stop.set
    return window


def main():
    api, outcome = Api(), []
    window = open_window(api)

    def test():
        window.events.loaded.wait(30)
        for _ in range(100):  # the page is only useful once it has reached this side
            if ready := window.evaluate_js("document.body.dataset.ready"):
                break
            time.sleep(0.1)
        outcome.append(self_test(Path(sys.argv[2])) if ready else "failed: the page did not start")
        window.destroy()

    testing = sys.argv[1:2] == ["--self-test"]
    webview.start(test if testing else None)
    if testing:
        result = outcome[0] if outcome else "failed: no window"
        Path(sys.argv[2]).with_suffix(".txt").write_text(result, encoding="utf8")
        sys.exit(not result.startswith("ok"))


if __name__ == "__main__":
    main()
