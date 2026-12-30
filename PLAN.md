# Rust overhaul

One crate, no workspace. Rust owns the songs and every change to a file; the page only draws and asks.

| Module | Job | Replaces |
|---|---|---|
| `ffmpeg.rs` | unpack and run the bundled FFmpeg: decode, encode, read a duration | `imageio_ffmpeg`, `subprocess` |
| `flac.rs` | read FLAC metadata: format, tags, pictures, cue sheet | `mutagen.flac` |
| `codec.rs` | find MP3, AAC and Ogg block patterns | `codec_traces.py` |
| `spectrum.rs` | spectrogram, treble edge, heat map for the page | `music_cleaner.py`, `drawing.py` |
| `id3.rs` | read and write ID3 frames byte for byte | `mutagen.id3` |
| `verdict.rs` | the verdict on a song | `music_cleaner.py` |
| `convert.rs` | FLAC tags to ID3, checked MP3s, library, bin | `music_cleaner.py` |
| `stream.rs` | hand a song to the page's player in pieces | new |
| `app.rs` | songs, jobs, commands | `app.py` |
| `main.rs` | window, self-test | `app.py` |

## Behaviour that must not change

- Only a codec pattern proves a fake: score >= 10 and all four groups agree. A treble edge only asks for a closer look, and only when it is a cliff: 15 dB, or 8.5 dB at 20.0 kHz where Opus stops. No real song of 241 has one.
- No MP3 is left behind unless its length and every tag were read back and match. An existing MP3 is never replaced.
- FLACs go to the Recycle Bin or Trash, or to `Removed fakes` where there is no bin. Nothing is deleted for good.
- Converting many songs never touches a FLAC that looks original.
- A song in one job's hands, or without a verdict, is left alone by every other job.
- Closing the window lets files in progress finish.

## Dependencies, and why each one

`tauri` window. `rfd` folder picker. `realfft` the maths. `flate2` unpacks FFmpeg. `anyhow` errors.
`serde` page messages. `windows` / `objc2-foundation` the system bin; Tauri already pulls both in.

FLAC and ID3 metadata are handled by hand, about 100 lines each. The `id3` crate drops a second front cover and splits
"AC/DC" from older tags in two, and some FLACs have an ID3 block in front.

## Checked against Python

The same verdict and reason on 171 real songs and 52 made fakes, and the same tags on every real song. The Python
version is in the history up to commit `1a28a01`.
