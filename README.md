# Music Cleaner

Finds FLACs that were made from MP3 or AAC files, shows their spectrum, converts them to 320 kbps MP3 with their tags, and removes the fake FLAC.

## Verdicts

- **Likely fake**: an MP3 or AAC encoding pattern was found. Ticked for you.
- **Check**: the treble stops sharply, or there is too little to judge. Look at the spectrum and listen before you convert.
- **Looks original**: no traces found. Fakes made from Ogg Vorbis or Opus, and some resampled AAC ones, can be missed.

## MP3 library

Tick songs (or "Tick all" under All songs), then "Add to MP3 library" and pick a separate folder. It gets a 320 kbps MP3 of each song with its tags, in the same subfolders. Your FLACs stay where they are. Songs already in the library are skipped, so you can run it again later. If a different song has the same name there, the app tells you and keeps the one in the library.

## Get the apps

Download them from the [latest release](https://github.com/bhargavkaranam1/Music-Cleaner/releases/latest).

Every push builds and tests the Windows and Mac apps. Pushing a version tag such as `v0.1.0` also publishes them as a release. To build for the computer you are on, run `python -m pip install pyinstaller pillow`, then `python build.py`.

The apps are not signed, so the first start needs one extra step:

- Windows: "More info", then "Run anyway"
- Mac: try to open it once, then System Settings > Privacy & Security > "Open Anyway"

The apps include [FFmpeg](https://ffmpeg.org), which has its own (GPL) license.

## Run from source

Needs Python 3.10 or newer. On Windows the app also needs Microsoft Edge WebView2, which Windows 11 already has.

- Windows: `py -m venv .venv`, `.venv\Scripts\python -m pip install -r requirements.txt`, `.venv\Scripts\python app.py`
- Mac (Python from python.org): `python3 -m venv .venv`, `.venv/bin/python -m pip install -r requirements.txt`, `.venv/bin/python app.py`

Self-checks: `python test_music_cleaner.py` and `python test_app.py`
