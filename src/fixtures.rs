//! Generated songs for the tests.
use std::{
    fs,
    ops::Deref,
    path::{Path, PathBuf},
};

use crate::ffmpeg;

/// A folder that is gone after the test.
pub struct Folder(PathBuf);

impl Folder {
    pub fn new(name: &str) -> Folder {
        let folder = std::env::temp_dir().join(format!("music-cleaner-{}-{name}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        Folder(folder)
    }
}

impl Deref for Folder {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        _ = fs::remove_dir_all(&self.0);
    }
}

pub fn run(args: &[&str], output: &Path) {
    fs::create_dir_all(output.parent().unwrap()).unwrap();
    let status = ffmpeg::command().args(["-y"]).args(args).arg(output).status().unwrap();
    assert!(status.success(), "{args:?}");
}

/// Stereo noise whose treble fades gently, like a real recording.
pub fn noise(path: &Path, seconds: u32) {
    let side = |seed| format!("anoisesrc=d={seconds}:seed={seed}:r=44100:a=0.9,firequalizer=gain='-2.5*f/1000':zero_phase=on");
    run(&["-filter_complex", &format!("{}[l];{}[r];[l][r]amerge", side(1), side(2)), "-sample_fmt", "s16"], path);
}

/// Give a FLAC these comments and PNG pictures in place of its own.
pub fn tag(path: &Path, comments: &[&str], pictures: &[(u32, &str, &[u8])]) {
    tag_as(path, comments, pictures, "image/png");
}

pub fn tag_as(path: &Path, comments: &[&str], pictures: &[(u32, &str, &[u8])], mime: &str) {
    let song = fs::read(path).unwrap();
    let mut at = 42; // after "fLaC" and STREAMINFO
    loop {
        let last = song[at] & 0x80 != 0;
        at += 4 + u32::from_be_bytes([0, song[at + 1], song[at + 2], song[at + 3]]) as usize;
        if last {
            break;
        }
    }
    let text = |t: &str| [&(t.len() as u32).to_le_bytes(), t.as_bytes()].concat();
    let big = |t: &[u8]| [&(t.len() as u32).to_be_bytes(), t].concat();
    let mut blocks = vec![(
        4u8,
        [text("test"), (comments.len() as u32).to_le_bytes().to_vec(), comments.iter().flat_map(|c| text(c)).collect()].concat(),
    )];
    for (kind, description, data) in pictures {
        blocks.push((6, [kind.to_be_bytes().to_vec(), big(mime.as_bytes()), big(description.as_bytes()), vec![0; 16], big(data)].concat()));
    }
    let mut out = song[..42].to_vec();
    out[4] &= 0x7f;
    for (i, (kind, body)) in blocks.iter().enumerate() {
        out.push(kind | if i + 1 == blocks.len() { 0x80 } else { 0 });
        out.extend(&(body.len() as u32).to_be_bytes()[1..]);
        out.extend(body);
    }
    fs::write(path, [&out, &song[at..]].concat()).unwrap();
}
