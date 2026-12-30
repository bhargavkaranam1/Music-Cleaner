//! Everything that changes files: checked MP3s with all tags, the MP3 library, and the bin.
use std::{
    fs::{self, File},
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use anyhow::{Context, Result, bail};

use crate::{
    ffmpeg,
    flac::Flac,
    id3::{self, Frame},
};

/// Where fakes go on drives without a bin. Never scanned.
const REMOVED: &str = "Removed fakes";

/// The ending of an unfinished MP3. Nobody else uses it, so no file of theirs is ever replaced.
const PARTIAL: &str = "music-cleaner.partial";

#[rustfmt::skip]
const FRAMES: [(&str, &[u8; 4]); 25] = [
    ("TITLE", b"TIT2"), ("ARTIST", b"TPE1"), ("ALBUM", b"TALB"), ("ALBUMARTIST", b"TPE2"), ("ALBUM ARTIST", b"TPE2"),
    ("COMPOSER", b"TCOM"), ("GENRE", b"TCON"), ("DATE", b"TDRC"), ("TRACKNUMBER", b"TRCK"), ("DISCNUMBER", b"TPOS"),
    ("COPYRIGHT", b"TCOP"), ("ISRC", b"TSRC"), ("LABEL", b"TPUB"), ("ORGANIZATION", b"TPUB"), ("BPM", b"TBPM"),
    ("CONDUCTOR", b"TPE3"), ("LYRICIST", b"TEXT"), ("COMPILATION", b"TCMP"), ("TITLESORT", b"TSOT"),
    ("ARTISTSORT", b"TSOP"), ("ALBUMSORT", b"TSOA"), ("ALBUMARTISTSORT", b"TSO2"), ("COMMENT", b"COMM"), ("LYRICS", b"USLT"),
    ("UNSYNCEDLYRICS", b"USLT"),
];

/// Every FLAC in the folder and below, in a stable order. Folders that cannot be opened are passed over.
pub fn find_flacs(folder: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<_> = fs::read_dir(folder).into_iter().flatten().flatten().collect();
    entries.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    let (mut songs, mut below) = (Vec::new(), Vec::new());
    for entry in entries {
        let (path, name) = (entry.path(), entry.file_name());
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            if name != REMOVED {
                below.extend(find_flacs(&path));
            }
        // macOS leaves "._song.flac" stubs on non-Mac drives; they hold no audio
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("flac")) && !name.to_string_lossy().starts_with("._") {
            songs.push(path);
        }
    }
    songs.append(&mut below);
    songs
}

/// Make the MP3 beside the FLAC, then bin the FLAC. Says what happened.
pub fn replace(flac: &Path, root: &Path) -> Result<String> {
    let mp3 = flac.with_extension("mp3");
    if Flac::read(flac, false)?.has_cue_sheet {
        bail!("Has an embedded cue sheet, which MP3 cannot store");
    }
    convert(flac, &mp3)?;
    let place = remove(flac, root).context("MP3 was made, but the FLAC could not be removed")?;
    Ok(format!("Converted to {}. FLAC moved to {place}", name(&mp3)))
}

/// Put an MP3 of the song in the same subfolder of the library; the music folder is only read. False if already there.
pub fn add_to_library(flac: &Path, root: &Path, library: &Path) -> Result<bool> {
    let mp3 = library.join(flac.strip_prefix(root)?).with_extension("mp3");
    let made = flac.with_extension("mp3"); // the FLAC may already be replaced by an MP3
    let source = if flac.exists() { flac } else { &made };
    if mp3.exists() {
        // shortcut: a different song of the same length passes for the same one, compare tags if that ever matters
        if (ffmpeg::duration(&mp3)? - ffmpeg::duration(source)?).abs() > 0.5 {
            bail!("A different song is already there as {}", name(&mp3));
        }
        return Ok(false);
    }
    fs::create_dir_all(mp3.parent().context("The library has no folder for this song")?)?;
    if source == flac {
        convert(flac, &mp3)?;
    } else {
        let part = mp3.with_extension(PARTIAL);
        let copied = fs::copy(source, &part).map_err(Into::into).and_then(|_| finish(source, &part, &mp3));
        clean_up(copied, &[&part])?;
    }
    Ok(true)
}

/// Write a checked MP3. Leaves no MP3 behind unless its audio and tags are complete.
fn convert(flac: &Path, mp3: &Path) -> Result<()> {
    if mp3.exists() {
        bail!(taken(mp3)); // before the long work; finish() makes sure
    }
    let info = Flac::read(flac, true)?;
    let frames = frames(flac, &info)?;
    let (audio, part) = (mp3.with_extension("music-cleaner.audio"), mp3.with_extension(PARTIAL));
    let made = (|| {
        ffmpeg::encode_mp3(flac, &audio)?;
        let mut file = File::create(&part)?;
        file.write_all(&id3::write(&frames)?)?;
        io::copy(&mut File::open(&audio)?, &mut file)?;
        file.sync_all()?;
        drop(file);
        if (ffmpeg::duration(&part)? - info.seconds()).abs() > 0.5 {
            bail!("The MP3 came out a different length");
        }
        if id3::read(&mut File::open(&part)?)? != frames {
            bail!("Some tags did not survive the conversion");
        }
        finish(flac, &part, mp3)
    })();
    clean_up(made, &[&audio, &part])
}

/// Give the finished file the song's date and its real name, unless that name is taken.
fn finish(source: &Path, part: &Path, mp3: &Path) -> Result<()> {
    File::options().write(true).open(part)?.set_modified(fs::metadata(source)?.modified()?)?;
    // renaming would replace an existing file, so claim the name first
    File::create_new(mp3).map_err(|e| if e.kind() == ErrorKind::AlreadyExists { anyhow::anyhow!(taken(mp3)) } else { e.into() })?;
    if let Err(e) = fs::rename(part, mp3) {
        _ = fs::remove_file(mp3);
        return Err(e.into());
    }
    #[cfg(windows)]
    windows_only::refresh_explorer(mp3);
    Ok(())
}

fn clean_up(result: Result<()>, temporary: &[&Path]) -> Result<()> {
    for file in temporary {
        _ = fs::remove_file(file);
    }
    result
}

fn taken(mp3: &Path) -> String {
    format!("{} already exists, so nothing was changed", name(mp3))
}

pub fn name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// Every FLAC tag goes to its standard ID3 frame, or to a named text when it would not fit unchanged.
pub fn frames(path: &Path, flac: &Flac) -> Result<Vec<Frame>> {
    let mut frames = id3::read(&mut File::open(path)?)?; // some downloaders also put an ID3 block in front of the FLAC
    let mut source: Vec<(&str, Vec<String>)> = Vec::new();
    for (key, value) in &flac.tags {
        match source.iter_mut().find(|(k, _)| k == key) {
            Some((_, values)) => values.push(value.clone()),
            None => source.push((key, vec![value.clone()])),
        }
    }
    for (number, total) in
        [("TRACKNUMBER", "TRACKTOTAL"), ("TRACKNUMBER", "TOTALTRACKS"), ("DISCNUMBER", "DISCTOTAL"), ("DISCNUMBER", "TOTALDISCS")]
    {
        let single = |key| source.iter().position(|(k, values)| *k == key && values.len() == 1);
        if let (Some(n), Some(t)) = (single(number), single(total))
            && !source[n].1[0].contains('/')
        {
            source[n].1[0] = format!("{}/{}", source[n].1[0], source[t].1[0]);
            source.remove(t);
        }
    }

    let mut used: Vec<&[u8; 4]> = Vec::new();
    for (key, values) in &source {
        let values: Vec<&str> = values.iter().map(String::as_str).collect();
        let id = FRAMES.iter().find(|(name, _)| name == key).map(|(_, id)| *id).filter(|id| !used.contains(id));
        let frame = match id {
            Some(b"USLT") if values.len() > 1 => None,
            Some(b"TDRC") if !values.iter().all(|v| is_date(v)) => None,
            Some(id @ (b"USLT" | b"COMM")) => Some(id3::long_text(id, &values.join("\0"))),
            Some(id) => Some(id3::text(id, &values)),
            None => None,
        };
        if let (Some(id), Some(frame)) = (id, frame) {
            used.push(id);
            frames.retain(|f| f.id != *id);
            frames.push(frame);
        } else {
            frames.push(id3::named_text(key, &values));
        }
    }

    let mut descriptions: Vec<String> = Vec::new();
    for picture in &flac.pictures {
        let mut description = picture.description.replace('\0', ""); // a zero would end it early
        while descriptions.contains(&description) {
            description.push(' '); // ID3 needs a different description for each picture
        }
        frames.push(id3::picture(picture.kind, &picture.mime, &description, &picture.data));
        descriptions.push(description);
    }
    Ok(frames)
}

/// ID3 dates are 1999, 1999-12, 1999-12-31 or 1999-12-31T23:59:59.
fn is_date(text: &str) -> bool {
    let shape: String = text.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
    shape.len() >= 4 && matches!(shape.len(), 4 | 7 | 10 | 13 | 16 | 19) && "0000-00-00T00:00:00".starts_with(&shape)
}

/// Move the file to the Recycle Bin or Trash, or to the "Removed fakes" folder on drives without one. Says where it went.
pub fn remove(path: &Path, root: &Path) -> Result<String> {
    let mut tries = 0;
    loop {
        if has_bin(path) {
            _ = to_bin(path); // whatever went wrong, the folder below is the answer
            if !path.exists() {
                return Ok(if cfg!(windows) { "the Recycle Bin" } else { "the Trash" }.into());
            }
        }
        match set_aside(path, root) {
            Ok(()) => return Ok(format!("\"{REMOVED}\"")),
            Err(e) if tries == 30 => return Err(e),
            Err(_) => tries += 1, // Windows refuses while something reads the file, such as our own spectrum or a virus scanner
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn set_aside(path: &Path, root: &Path) -> Result<()> {
    let first = root.join(REMOVED).join(path.strip_prefix(root)?);
    fs::create_dir_all(first.parent().context("The file is in no folder")?)?;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let mut target = first.clone();
    for count in 2.. {
        if !target.exists() {
            break;
        }
        target = first.with_file_name(format!("{stem} ({count}).flac"));
    }
    Ok(fs::rename(path, target)?)
}

/// Windows deletes for good on network drives and USB sticks, so only trust the bin on fixed ones.
fn has_bin(path: &Path) -> bool {
    if cfg!(debug_assertions) && std::env::var_os("MUSIC_CLEANER_TEST").is_some() {
        return false; // the window test must not fill the real bin
    }
    #[cfg(windows)]
    return windows_only::is_fixed_drive(path);
    #[cfg(not(windows))]
    return path.is_absolute();
}

#[cfg(windows)]
use windows_only::to_bin;

#[cfg(windows)]
mod windows_only {
    use std::path::{Component, Path};

    use anyhow::{Context, Result};
    use windows::{
        Win32::{
            Storage::FileSystem::GetDriveTypeW,
            System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize},
            UI::Shell::{
                FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, FOFX_ADDUNDORECORD, FOFX_EARLYFAILURE,
                FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IShellItem, SHCNE_UPDATEDIR, SHCNF_PATHW, SHChangeNotify,
                SHCreateItemFromParsingName,
            },
        },
        core::HSTRING,
    };

    pub fn is_fixed_drive(path: &Path) -> bool {
        let Some(Component::Prefix(drive)) = path.components().next() else { return false };
        let mut root = drive.as_os_str().to_owned();
        root.push("\\");
        const FIXED: u32 = 3;
        // SAFETY: the string outlives the call
        unsafe { GetDriveTypeW(&HSTRING::from(root)) == FIXED }
    }

    pub fn to_bin(path: &Path) -> Result<()> {
        // SAFETY: COM is started and stopped on this thread, and `recycle` lets go of its objects before that
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let result = recycle(path);
            CoUninitialize();
            result
        }
    }

    /// SAFETY: COM must be running on this thread.
    unsafe fn recycle(path: &Path) -> Result<()> {
        unsafe {
            let job: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            // ask before anything is destroyed instead of recycled, for example when it is too big for the bin
            job.SetOperationFlags(
                FOF_NOCONFIRMATION
                    | FOF_NOERRORUI
                    | FOF_SILENT
                    | FOF_WANTNUKEWARNING
                    | FOFX_ADDUNDORECORD
                    | FOFX_EARLYFAILURE
                    | FOFX_RECYCLEONDELETE,
            )?;
            let file: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
            job.DeleteItem(&file, None)?;
            job.PerformOperations().context("Windows could not recycle the file")
        }
    }

    /// Explorer can miss the rename on exFAT drives and keep showing ".partial".
    pub fn refresh_explorer(file: &Path) {
        let folder = HSTRING::from(file.parent().unwrap_or(file));
        // SAFETY: SHCNF_PATHW says the pointer is a path, and it outlives the call
        unsafe { SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW, Some(folder.as_ptr().cast()), None) }
    }
}

#[cfg(target_os = "macos")]
fn to_bin(path: &Path) -> Result<()> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, None).map_err(|e| anyhow::anyhow!("{e}"))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn to_bin(_: &Path) -> Result<()> {
    bail!("No bin on this system")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Folder, noise, run, tag};

    fn text_of(frames: &[Frame], id: &[u8; 4]) -> Vec<String> {
        frames.iter().filter(|f| f.id == *id).map(|f| String::from_utf8_lossy(&f.body[1..]).replace('\0', "|")).collect()
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(folder).unwrap().map(|e| name(&e.unwrap().path())).collect();
        names.sort();
        names
    }

    #[test]
    fn every_tag_and_picture_reaches_the_mp3() {
        let folder = Folder::new("tags");
        let (song, mp3) = (folder.join("Sóng 100%.flac"), folder.join("Sóng 100%.mp3"));
        noise(&song, 4);
        let tags = [
            "title=Tïtle",
            "ARTIST=A",
            "artist=B",
            "date=sometime in 1999",
            "tracknumber=3",
            "tracktotal=12",
            "discnumber=1/2",
            "lyrics=one\ntwo",
            "comment=",
            "my custom=x",
            "my custom=y",
            "label=L",
            "organization=O",
            "album=AC/DC",
        ];
        tag(&song, &tags, &[(3, "\0", b"front"), (3, "", b"other")]);
        convert(&song, &mp3).unwrap();

        let made = id3::read(&mut File::open(&mp3).unwrap()).unwrap();
        for (id, expected) in [
            (b"TIT2", vec!["Tïtle"]),
            (b"TPE1", vec!["A|B"]),
            (b"TRCK", vec!["3/12"]),
            (b"TPOS", vec!["1/2"]),
            (b"TALB", vec!["AC/DC"]),
            (b"USLT", vec!["XXX|one\ntwo"]),
            (b"TPUB", vec!["L"]),
            (b"COMM", vec![]),
            (b"TDRC", vec![]),
            (b"TXXX", vec!["DATE|sometime in 1999", "MY CUSTOM|x|y", "ORGANIZATION|O"]),
            (b"APIC", vec!["image/png|\u{3}|front", "image/png|\u{3} |other"]),
        ] {
            assert_eq!(text_of(&made, id), expected, "{}", String::from_utf8_lossy(id));
        }
        assert_eq!(fs::metadata(&mp3).unwrap().modified().unwrap(), fs::metadata(&song).unwrap().modified().unwrap());
        assert_eq!(names(&folder), ["Sóng 100%.flac", "Sóng 100%.mp3"], "no temporary files stay behind");
    }

    #[test]
    fn a_cover_without_a_type_gets_one() {
        let folder = Folder::new("mime");
        let song = folder.join("a.flac");
        noise(&song, 2);
        crate::fixtures::tag_as(&song, &[], &[(3, "", b"\x89PNG"), (4, "", b"\xff\xd8")], "");
        let types: Vec<_> = Flac::read(&song, true).unwrap().pictures.into_iter().map(|p| p.mime).collect();
        assert_eq!(types, ["image/png", "image/jpeg"]);
    }

    #[test]
    fn tags_in_front_are_carried_over() {
        let folder = Folder::new("id3");
        let song = folder.join("a.flac");
        noise(&song, 2);
        tag(&song, &["title=New"], &[]);
        let front = [id3::text(b"TIT2", &["Old"]), id3::text(b"TPE1", &["AC/DC"])];
        fs::write(&song, [id3::write(&front).unwrap(), fs::read(&song).unwrap()].concat()).unwrap();
        convert(&song, &folder.join("a.mp3")).unwrap();
        let made = id3::read(&mut File::open(folder.join("a.mp3")).unwrap()).unwrap();
        assert_eq!((text_of(&made, b"TIT2"), text_of(&made, b"TPE1")), (vec!["New".to_owned()], vec!["AC/DC".to_owned()]));
    }

    #[test]
    fn a_refused_song_leaves_everything_as_it_was() {
        let folder = Folder::new("refuse");
        let song = folder.join("a.flac");
        noise(&song, 4);
        let whole = fs::read(&song).unwrap();
        fs::write(&song, &whole[..whole.len() / 2]).unwrap();
        assert!(replace(&song, &folder).is_err(), "damaged");
        assert_eq!(names(&folder), ["a.flac"]);

        fs::write(&song, &whole).unwrap();
        fs::write(folder.join("a.mp3"), "mine").unwrap();
        assert!(replace(&song, &folder).unwrap_err().to_string().contains("already exists"));
        fs::write(folder.join("a.x"), "made").unwrap();
        assert!(finish(&song, &folder.join("a.x"), &folder.join("a.mp3")).is_err(), "the name was taken during the work");
        assert_eq!(fs::read(folder.join("a.mp3")).unwrap(), b"mine");

        let with_cue = folder.join("cue.flac");
        fs::write(&with_cue, [&whole[..42], &[5, 0, 0, 1, 0], &whole[42..]].concat()).unwrap();
        assert!(replace(&with_cue, &folder).unwrap_err().to_string().contains("cue sheet"));
        assert!(with_cue.exists());
    }

    #[test]
    fn the_library_gets_copies_and_the_music_stays() {
        let folder = Folder::new("library");
        let (root, library) = (folder.join("music"), folder.join("library"));
        let song = root.join("sub/a.flac");
        noise(&song, 4);
        assert!(add_to_library(&song, &root, &library).unwrap());
        assert_eq!(names(&root.join("sub")), ["a.flac"]);
        assert!(!add_to_library(&song, &root, &library).unwrap(), "already there");

        let copy = library.join("sub/a.mp3");
        convert(&song, &song.with_extension("mp3")).unwrap();
        set_aside(&song, &root).unwrap();
        fs::remove_file(&copy).unwrap();
        assert!(add_to_library(&song, &root, &library).unwrap(), "the MP3 made earlier is used");
        assert_eq!(fs::read(&copy).unwrap(), fs::read(song.with_extension("mp3")).unwrap());

        noise(&song, 2);
        assert!(add_to_library(&song, &root, &library).unwrap_err().to_string().contains("different song"));
        assert_eq!(names(&library.join("sub")), ["a.mp3"]);
    }

    #[test]
    fn removed_fakes_keep_their_place_and_are_not_scanned_again() {
        let folder = Folder::new("removed");
        let song = folder.join("sub/a.flac");
        for text in ["one", "two"] {
            fs::create_dir_all(song.parent().unwrap()).unwrap();
            fs::write(&song, text).unwrap();
            set_aside(&song, &folder).unwrap();
        }
        assert_eq!(names(&folder.join(REMOVED).join("sub")), ["a (2).flac", "a.flac"]);
        fs::write(folder.join("._b.flac"), "").unwrap();
        fs::write(folder.join("B.FLAC"), "").unwrap();
        assert_eq!(find_flacs(&folder), [folder.join("B.FLAC")]);
    }

    #[test]
    fn dates_that_fit_id3() {
        assert!(["1999", "1999-12", "1999-12-31", "1999-12-31T23:59"].iter().all(|d| is_date(d)));
        assert!(!["", "99", "1999-", "1999-1-5", "31.12.1999", "sometime in 1999", "1999-12-31T23:59:59Z"].iter().any(|d| is_date(d)));
    }

    #[cfg(windows)]
    #[test]
    fn a_file_that_is_being_read_is_removed_a_moment_later() {
        let folder = Folder::new("busy");
        let song = folder.join("a.flac");
        fs::write(&song, "x").unwrap();
        let reader = std::os::windows::fs::OpenOptionsExt::share_mode(File::options().read(true), 1).open(&song).unwrap();
        let letting_go = thread::spawn(move || {
            thread::sleep(Duration::from_millis(400));
            drop(reader);
        });
        assert!(set_aside(&song, &folder).is_err(), "Windows refuses at first");
        // SAFETY: only makes has_bin say no, for every test in this process; none of them needs the bin
        unsafe { std::env::set_var("MUSIC_CLEANER_TEST", "1") };
        remove(&song, &folder).unwrap();
        letting_go.join().unwrap();
        assert!(!song.exists() && folder.join(REMOVED).join("a.flac").exists());
    }

    #[cfg(windows)]
    #[test]
    fn only_fixed_drives_have_a_bin() {
        assert!(windows_only::is_fixed_drive(Path::new(env!("CARGO_MANIFEST_DIR"))));
        assert!(!windows_only::is_fixed_drive(Path::new("//localhost/C$/x.flac")) && !windows_only::is_fixed_drive(Path::new("x.flac")));
    }

    #[test]
    fn durations_are_read() {
        let folder = Folder::new("duration");
        let song = folder.join("a.flac");
        run(&["-f", "lavfi", "-i", "sine=d=65.5"], &song);
        assert!((ffmpeg::duration(&song).unwrap() - 65.5).abs() < 0.02);
    }
}
