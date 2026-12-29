"""Build the app for the computer this runs on: dist/Music Cleaner.exe, or dist/Music Cleaner.app on a Mac.

Needs: python -m pip install -r requirements.txt pyinstaller pillow
"""
import os
import sys

import PyInstaller.__main__

PyInstaller.__main__.run([
    "app.py", "--name", "Music Cleaner", "--windowed", "--noconfirm", "--clean",
    "--icon", "icon.png", "--add-data", f"icon.png{os.pathsep}.",
    # one file is easiest to share on Windows; a Mac .app is already a single item
    "--onedir" if sys.platform == "darwin" else "--onefile",
])
