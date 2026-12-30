# Music Cleaner

Finds FLACs that were made from MP3, AAC or Ogg files, shows their spectrum, converts them to 320 kbps MP3 with their tags, and removes the fake FLAC.

## Verdicts

- **Likely fake**: an MP3, AAC or Ogg encoding pattern was found. Ticked for you.
- **Check**: the treble stops like a cliff, as Opus and other encoders leave it, or there is too little to judge. Look at the spectrum and listen before you convert.
- **Looks original**: no traces found. That is no proof: a few fakes can be missed, mostly ones made from WMA or from an MP3 whose speed was changed.

## Listen

Play a song under its spectrum, or click anywhere in the spectrum to hear it from there. While music plays, the next song you open plays too. After a conversion you hear the new MP3.

## Keyboard

Press `?` for all keys. The arrow keys move through the songs, `P` plays one, `K` keeps it, `C` converts it and `Space` ticks it for later.

## MP3 library

Tick songs (or "Tick all" under All songs), then "Add to MP3 library" and pick a separate folder. It gets a 320 kbps MP3 of each song with its tags, in the same subfolders. Your FLACs stay where they are. Songs already in the library are skipped, so you can run it again later. If a different song has the same name there, the app tells you and keeps the one in the library.

## Get the apps

Download them from the [latest release](https://github.com/bhargavkaranam1/Music-Cleaner/releases/latest).

Every push builds and tests the Windows and Mac apps. Pushing a version tag such as `v0.1.0` also publishes them as a release.

The apps are not signed, so the first start needs one extra step:

- Windows: "More info", then "Run anyway"
- Mac: try to open it once, then System Settings > Privacy & Security > "Open Anyway"

The apps include [FFmpeg](https://ffmpeg.org), which has its own (GPL) license.

## Build it yourself

Needs [Rust](https://rustup.rs) and, on Windows, the Visual Studio C++ build tools. On Windows the app also needs Microsoft Edge WebView2, which Windows 11 already has.

1. Put an FFmpeg program at `ffmpeg/ffmpeg.exe` (Windows) or `ffmpeg/ffmpeg` (Mac). It is packed into the app.
2. `cargo build --release` makes `target/release/music-cleaner.exe`. For a Mac app, run `npx @tauri-apps/cli@2 build --bundles app`.

Checks: `cargo test`, and on Windows `cargo build` then `node tests/window.mjs`, which uses the real window. `PLAN.md` explains how the code is laid out.
