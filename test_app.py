"""Self-check of the window: clicks through the real page with generated songs. Run: python test_app.py"""
import json
import subprocess
import sys
import tempfile
import time
import traceback
from pathlib import Path

import webview
from mutagen.flac import FLAC

import app
import music_cleaner as mc

HOSTILE = "<img src=x onerror=document.body.dataset.hacked=1>"
problems = []


def check(root, library, window, api):
    js = window.evaluate_js

    def hit(element):
        """Click what a pointer would really reach at that spot, so a layer lying on top is caught."""
        reached = js(f"""(() => {{ const e = {element}, r = e.getBoundingClientRect()
            const top = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)
            if (top && e.contains(top)) {{ top.dispatchEvent(new MouseEvent('click', {{ bubbles: true }})); return 'yes' }}
            return top ? top.id || top.className || top.tagName : 'nothing' }})()""")
        assert reached == "yes", f"{element} is covered by {reached}"

    def click(element):
        hit(f"document.getElementById('{element}')")

    def open_tab(number):
        hit(f"document.querySelectorAll('.tab')[{number}]")

    def row(name):
        return f"rows.get([...songs.values()].find(s => s.file === '{name}').id)"

    def until(condition):
        for _ in range(400):
            if js(condition):
                return
            time.sleep(0.05)
        raise AssertionError(f"never happened: {condition}")

    def finish():
        """Wait for the running job to report its result. A short one can start and end between two looks."""
        until("document.getElementById('status').textContent && !busy")

    def begin(element):
        js("document.getElementById('status').textContent = ''")
        click(element)

    def names():
        return sorted(json.loads(js("JSON.stringify(list.map(s => s.file))")))

    def flacs():
        return sorted(p.name for p in root.glob("*.flac"))

    until("document.body.dataset.ready === 'yes'")
    js("window.bad = []; addEventListener('error', e => bad.push(e.message)); addEventListener('unhandledrejection', e => bad.push(String(e.reason)))")
    everything = flacs()

    # a tab opened in the middle of a scan shows only its own songs
    api._scan(root)
    until("songs.size === " + str(len(everything)))
    assert js("busy") and js("[...songs.values()].some(s => s.verdict === 'Waiting')"), "songs are listed before they are judged"
    assert js("ticks.size") < 6, "a tick needs a verdict"
    until("songs.has(shown)")  # the panel is never left empty

    # songs that have their verdict can be opened, ticked and kept while the scan goes on
    until("[...songs.values()].filter(s => s.verdict !== 'Waiting').length > 1")
    judged = js("list.find(s => s.verdict !== 'Waiting').file")
    hit(row(judged))
    assert js("songs.get(shown).file") == judged, "a click opens the song"
    before = js("ticks.size")
    hit(row(judged) + ".querySelector('.box')")
    assert abs(js("ticks.size") - before) >= 1, "a click ticks the song"
    waiting = [key for key, song in api._songs.items() if song.verdict == app.WAITING][-1]
    api.keep([waiting]), api.delete(waiting)
    assert api._songs[waiting].verdict == app.WAITING, "a song without a verdict is left alone"
    assert js("busy") and not js("document.getElementById('keep').disabled")
    click("keep")
    until(f"[...songs.values()].find(s => s.file === '{judged}').verdict === 'Kept'")
    assert api._busy, "the scan goes on"
    assert flacs() == everything
    open_tab(2)
    until("!busy")
    api._songs[js("[...songs.values()].find(s => s.verdict === 'Kept').id")].verdict = verdict = {"f": mc.FAKE, "c": mc.CHECK, "r": mc.ORIGINAL}[judged[0]]
    js(f"[...songs.values()].find(s => s.file === '{judged}').verdict = '{verdict}'; render()")  # back to how the scan left it
    assert names() == ["check.flac"] and js("tab[0]") == mc.CHECK
    open_tab(0)
    until("document.querySelectorAll('.row').length > 3")
    assert HOSTILE in js("document.getElementById('rows').textContent"), "tags are shown as plain text"

    # library: a failed song keeps its tick and the scan's explanation, and nothing in the music folder changes
    click("clear")
    click("tick-all")
    real = root / "real1.flac"
    whole = real.read_bytes()
    real.write_bytes(whole[: len(whole) // 2])
    begin("library")
    finish()
    assert js("ticks.size") == 1 and js("songs.get(shown).file") == "real1.flac"
    assert "Not added" in js("document.getElementById('why').textContent") and "fine" in js("document.getElementById('why').textContent")
    real.write_bytes(whole)
    begin("library")
    finish()
    assert js("document.getElementById('why').textContent") == "fine" and js("ticks.size") == 0
    assert len(list(library.glob("*.mp3"))) == len(everything) and flacs() == everything

    # with every tick on, Convert takes only the fakes and checks
    click("tick-all")
    click("convert")
    until("document.getElementById('ask').open")
    click("ask-no")
    time.sleep(0.3)
    assert flacs() == everything and not api._busy, "Cancel must change nothing"
    click("convert")
    until("document.getElementById('ask').open")
    begin("ask-yes")
    open_tab(5)
    finish()
    assert flacs() == ["real1.flac", "real2.flac"], "Convert must never bin an original"
    assert len(names()) == len(everything) - 2
    js("document.getElementById('status').textContent = ''")
    api.convert_ticked([key for key, song in api._songs.items() if song.verdict == mc.ORIGINAL])
    finish()
    assert flacs() == ["real1.flac", "real2.flac"], "not even if the page asks for it"

    # rows answer to a click in the All tab too, once everything is done
    open_tab(0)
    for name in ("real2.flac", "real1.flac"):
        js("document.getElementById('scroll').scrollTop = 30")
        there = js("document.getElementById('scroll').scrollTop")
        hit(row(name))
        time.sleep(0.4)
        assert js("document.getElementById('scroll').scrollTop") == there, "a click must not move the list"
        assert js("songs.get(shown).file") == name

    # one song at a time, moving on to the next
    open_tab(3)
    until("songs.get(shown)?.file === 'real1.flac'")
    begin("keep")
    until("songs.get(shown)?.file === 'real2.flac'")
    finish()
    click("delete")
    until("document.getElementById('ask').open")
    begin("ask-yes")
    until("list.length === 0")
    finish()
    assert flacs() == ["real1.flac"]
    assert js("bad.length") == 0 and not js("document.body.dataset.hacked"), js("JSON.stringify(bad)")


def main():
    with tempfile.TemporaryDirectory() as tmp:
        root, library = Path(tmp, "music"), Path(tmp, "library")
        root.mkdir()
        for name in [f"fake{i}" for i in range(6)] + ["check", "real1", "real2"]:
            subprocess.run([mc.FFMPEG[0], "-v", "error", "-f", "lavfi", "-i", "sine=d=3", str(root / f"{name}.flac")], check=True)
        song = FLAC(root / "fake0.flac")
        song["title"] = song["artist"] = HOSTILE
        song.save()
        found = {"fake": (mc.FAKE, "pattern"), "chec": (mc.CHECK, "treble"), "real": (mc.ORIGINAL, "fine")}

        def analyse(path):
            time.sleep(0.5)
            return found[path.stem[:4]]

        mc.analyse = analyse
        mc.send2trash = lambda path: Path(path).unlink()
        api = app.Api()
        api._pick = lambda: library
        window = app.open_window(api)

        def run():
            try:
                window.events.loaded.wait(30)
                check(root, library, window, api)
            except Exception:
                problems.append(traceback.format_exc())
            finally:
                window.destroy()

        webview.start(run)


main()
print("\n".join(problems) or "ok")
sys.exit(bool(problems))
