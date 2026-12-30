//! Runs the FFmpeg that is packed into the app.
use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
};

use anyhow::{Context, Result, bail};

static PROGRAM: OnceLock<PathBuf> = OnceLock::new();

/// Unpack FFmpeg into `folder`, unless this version is there already.
pub fn unpack(folder: &Path) -> Result<()> {
    _ = PROGRAM.set(unpack_as(folder, &std::process::id().to_string())?);
    Ok(())
}

fn unpack_as(folder: &Path, part: &str) -> Result<PathBuf> {
    let size: u64 = env!("FFMPEG_SIZE").parse()?;
    let program = folder.join(format!("ffmpeg-{size}{}", std::env::consts::EXE_SUFFIX));
    let ready = || fs::metadata(&program).is_ok_and(|m| m.len() == size);
    if !ready() {
        fs::create_dir_all(folder)?;
        let part = folder.join(format!("{part}.partial"));
        let packed: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ffmpeg.gz"));
        io::copy(&mut flate2::read::GzDecoder::new(packed), &mut File::create(&part)?)?;
        #[cfg(unix)]
        fs::set_permissions(&part, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        if let Err(e) = fs::rename(&part, &program) {
            _ = fs::remove_file(&part);
            if !ready() {
                return Err(e.into()); // otherwise a second window was faster
            }
        }
        for old in fs::read_dir(folder)?.flatten().filter(|f| f.path() != program && f.file_name().to_string_lossy().starts_with("ffmpeg-"))
        {
            _ = fs::remove_file(old.path()); // about 100 MB each
        }
    }
    Ok(program)
}

pub fn command() -> Command {
    #[cfg(test)]
    let program = PROGRAM.get_or_init(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("ffmpeg/ffmpeg"));
    #[cfg(not(test))]
    let program = PROGRAM.get().map_or(Path::new("ffmpeg"), |p| p);
    let mut command = Command::new(program);
    command.arg("-nostdin").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // no console window
    command
}

/// What to decode: all of the song, or `seconds` from `start` at another sample rate.
pub struct Excerpt {
    pub start: f64,
    pub seconds: f64,
    pub rate: u32,
}

/// Decode `path` and hand over `block` samples at a time. An incomplete last block is left out.
pub fn decode(path: &Path, threads: u8, channels: u8, excerpt: Option<Excerpt>, block: usize, mut each: impl FnMut(&[f32])) -> Result<()> {
    let mut command = command();
    command.args(["-v", "error", "-xerror", "-threads", &threads.to_string()]);
    if let Some(e) = &excerpt {
        command.args(["-ss", &e.start.to_string(), "-t", &e.seconds.to_string()]);
    }
    command.arg("-i").arg(path).args(["-map", "0:a:0", "-ac", &channels.to_string()]);
    if let Some(e) = &excerpt {
        command.args(["-ar", &e.rate.to_string()]);
    }
    let mut child = command.args(["-f", "f32le", "-"]).stdout(Stdio::piped()).spawn().context("FFmpeg did not start")?;
    let mut output = child.stdout.take().context("FFmpeg has no output")?;
    let (mut bytes, mut samples) = (vec![0; block * 4], vec![0.0; block]);
    loop {
        match output.read_exact(&mut bytes) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
        for (sample, b) in samples.iter_mut().zip(bytes.as_chunks::<4>().0) {
            *sample = f32::from_le_bytes(*b);
        }
        each(&samples);
    }
    if !child.wait()?.success() {
        bail!("The audio is damaged and could not be read to the end");
    }
    Ok(())
}

/// Write the audio of `flac` to `mp3` at 320 kbps, without any tags.
pub fn encode_mp3(flac: &Path, mp3: &Path) -> Result<()> {
    let run = command()
        .args(["-v", "error", "-xerror", "-threads", "1", "-y", "-i"])
        .arg(flac)
        .args(["-map", "0:a:0", "-map_metadata", "-1", "-c:a", "libmp3lame", "-b:a", "320k", "-id3v2_version", "0", "-f", "mp3"])
        .arg(mp3)
        .stderr(Stdio::piped())
        .output()
        .context("FFmpeg did not start")?;
    if !run.status.success() {
        let problem = String::from_utf8_lossy(&run.stderr);
        bail!("Conversion failed: {}", problem.trim().lines().last().unwrap_or("no reason given"));
    }
    Ok(())
}

/// How many seconds the file plays, by its own headers.
pub fn duration(path: &Path) -> Result<f64> {
    let run = command().arg("-i").arg(path).stderr(Stdio::piped()).output().context("FFmpeg did not start")?;
    let text = String::from_utf8_lossy(&run.stderr);
    text.split_once("Duration: ")
        .and_then(|(_, rest)| rest.get(..11))
        .and_then(|hms| hms.split(':').try_fold(0.0, |sum, part| Some(sum * 60.0 + part.parse::<f64>().ok()?)))
        .with_context(|| format!("Could not read how long {} is", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_windows_can_start_at_once_and_old_versions_go() {
        let folder = crate::fixtures::Folder::new("unpack");
        fs::write(folder.join("ffmpeg-1.exe"), "old").unwrap();
        std::thread::scope(|s| {
            for part in ["a", "b"] {
                let folder = &folder;
                s.spawn(move || unpack_as(folder, part).unwrap());
            }
        });
        let names: Vec<_> = fs::read_dir(&*folder).unwrap().map(|f| f.unwrap().file_name()).collect();
        assert_eq!(names.len(), 1, "{names:?}");
        assert!(Command::new(folder.join(&names[0])).arg("-version").stdout(Stdio::null()).status().unwrap().success());
    }
}
