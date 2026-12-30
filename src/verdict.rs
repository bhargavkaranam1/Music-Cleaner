//! Decides what a song is.
use std::path::Path;

use anyhow::Result;
use serde::Serialize;

use crate::{
    codec,
    ffmpeg::{self, Excerpt},
    flac::Flac,
    spectrum::{Spectrum, Treble},
};

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub enum Verdict {
    Waiting,
    #[serde(rename = "Likely fake")]
    Fake,
    Check,
    #[serde(rename = "Looks original")]
    Original,
    Error,
    Converted,
    Kept,
    Deleted,
}

/// Only the codec pattern proves a fake; the treble test just asks for a closer look.
pub fn judge(path: &Path) -> Result<(Verdict, String)> {
    let flac = Flac::read(path, false)?;
    let treble = Spectrum::read(path, &flac, 1)?.treble();
    // an MP3 or AAC file may have been resampled on its way to FLAC, so look at both of their usual rates
    for rate in if flac.rate == 44100 { &[44100][..] } else { &[44100, 48000] } {
        let (left, right) = middle(path, &flac, *rate)?;
        if let Some(name) = codec::find(&left, &right) {
            return Ok((Verdict::Fake, format!("{name} encoding pattern found")));
        }
    }
    Ok(match treble {
        Treble::TooShort => (Verdict::Check, "Too short or sample rate too low to judge".into()),
        Treble::StopsAt(khz, share) => {
            let share = share * 100.0;
            (Verdict::Check, format!("Treble stops at {khz:.1} kHz in {share:.0}% of the loud parts, but no MP3 or AAC pattern"))
        }
        Treble::Quiet => (Verdict::Check, "Too little treble to judge".into()),
        Treble::Fades => (Verdict::Original, "No MP3 or AAC traces found".into()),
    })
}

/// The middle minute of the song, left and right.
pub fn middle(path: &Path, flac: &Flac, rate: u32) -> Result<(Vec<f32>, Vec<f32>)> {
    let excerpt = Excerpt { start: (flac.seconds() / 2.0 - 30.0).max(0.0), seconds: 60.0, rate };
    let (mut left, mut right) = (Vec::new(), Vec::new());
    ffmpeg::decode(path, 1, 2, Some(excerpt), 1024, |block| {
        for [l, r] in block.as_chunks().0 {
            left.push(*l);
            right.push(*r);
        }
    })?;
    Ok((left, right))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Folder, noise, run};

    #[test]
    fn only_a_real_cut_in_the_treble_asks_for_a_check() {
        let folder = Folder::new("treble");
        let real = folder.join("real.flac");
        noise(&real, 20);
        for (name, gain, verdict) in
            [("cut", "if(lt(f,19000),0,-70)", Verdict::Check), ("weaker", "-12*clip((f-18600)/1000,0,1)", Verdict::Original)]
        {
            let song = folder.join(format!("{name}.flac"));
            let filter = format!("firequalizer=gain='{gain}'");
            run(&["-i", real.to_str().unwrap(), "-af", &filter], &song);
            let (found, reason) = judge(&song).unwrap();
            assert_eq!(found, verdict, "{name}: {reason}");
            assert_eq!(reason.contains("Treble stops at"), name == "cut", "{reason}");
        }
    }

    #[test]
    fn fakes_are_found_and_the_real_song_is_not() {
        let folder = Folder::new("verdict");
        let real = folder.join("real.flac");
        noise(&real, 20);
        assert_eq!(judge(&real).unwrap().0, Verdict::Original);
        let real = real.to_str().unwrap();
        let fakes: [(&str, &[&str], &[&str]); 6] = [
            ("128.mp3", &["-b:a", "128k"], &[]),
            ("256.mp3", &["-b:a", "256k"], &["-ar", "96000"]),
            ("320.mp3", &["-b:a", "320k"], &[]),
            // trimmed and quieter, so the codec's blocks no longer start at sample 0
            ("v0.mp3", &["-q:a", "0"], &["-af", "atrim=start_sample=12345,volume=-2dB"]),
            ("aac.m4a", &["-c:a", "aac", "-b:a", "256k"], &["-af", "atrim=start_sample=12345,volume=-2dB"]),
            ("48.mp3", &["-ar", "48000", "-b:a", "192k"], &[]),
        ];
        for (name, encode, decode) in fakes {
            let (lossy, fake) = (folder.join(name), folder.join(format!("{name}.flac")));
            run(&[&["-i", real], encode].concat(), &lossy);
            run(&[&["-i", lossy.to_str().unwrap()], decode].concat(), &fake);
            let (verdict, reason) = judge(&fake).unwrap();
            assert!(verdict == Verdict::Fake && reason.contains("pattern"), "{name}: {verdict:?}, {reason}");
        }
    }

    #[test]
    fn too_little_to_judge_is_never_called_fake() {
        let folder = Folder::new("silence");
        for (name, source) in [("silence", "anullsrc=d=20"), ("short", "sine=d=1"), ("low", "anoisesrc=d=20:r=22050")] {
            let song = folder.join(format!("{name}.flac"));
            run(&["-f", "lavfi", "-i", source], &song);
            assert_eq!(judge(&song).unwrap().0, Verdict::Check, "{name}");
        }
        std::fs::write(folder.join("broken.flac"), [b'x'; 900]).unwrap();
        assert!(judge(&folder.join("broken.flac")).unwrap_err().to_string().contains("not a valid FLAC"));
    }
}
