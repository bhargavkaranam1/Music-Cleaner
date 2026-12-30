//! Owns the songs and the background work, and tells the page what happens. Knows nothing about windows.
use std::{
    collections::HashSet,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        mpsc::{Receiver, Sender, channel},
    },
    thread::{self, JoinHandle},
};

use anyhow::{Result, anyhow, bail};
use serde::Serialize;

use crate::{
    convert,
    flac::Flac,
    spectrum::{Spectrum, Treble},
    verdict::{self, Verdict},
};

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Event {
    Scan {
        name: String,
        path: String,
    },
    Song(Song),
    Working {
        id: usize,
    },
    Progress {
        doing: &'static str,
        count: usize,
        total: usize,
    },
    /// `alone`: a single song was dealt with, maybe beside a big job. `failed` songs are worth showing.
    Done {
        alone: bool,
        status: String,
        failed: Vec<usize>,
    },
}

#[derive(Clone, Debug, Serialize)]
pub struct Song {
    id: usize,
    #[serde(skip)]
    path: PathBuf,
    file: String,
    folder: String,
    title: String,
    artist: String,
    album: String,
    length: f64,
    meta: String,
    verdict: Verdict,
    reason: String,
    /// What went wrong without changing the verdict.
    problem: String,
    /// This is the verdict of a scan, not a decision.
    new: bool,
}

#[derive(Default)]
struct State {
    root: PathBuf,
    songs: Vec<Song>,
    /// Songs that a job has in its hands right now.
    held: HashSet<usize>,
    /// A scan, a conversion of many or the library is running.
    busy: bool,
}

pub struct App {
    state: Mutex<State>,
    tell: Sender<Event>,
    stop: AtomicBool,
    jobs: Mutex<Vec<JoinHandle<()>>>,
}

impl App {
    pub fn new() -> (Arc<App>, Receiver<Event>) {
        let (tell, events) = channel();
        (Arc::new(App { state: Mutex::default(), tell, stop: AtomicBool::new(false), jobs: Mutex::default() }), events)
    }

    /// Files already being converted are finished; the rest are left alone.
    pub fn finish(&self) {
        self.stop.store(true, Relaxed);
        for job in lock(&self.jobs).drain(..) {
            _ = job.join();
        }
    }

    pub fn can_scan(&self) -> bool {
        let state = lock(&self.state);
        !state.busy && state.held.is_empty()
    }

    pub fn scan(self: &Arc<App>, root: PathBuf) {
        {
            let mut state = lock(&self.state);
            if state.busy || !state.held.is_empty() {
                return;
            }
            *state = State { root: root.clone(), busy: true, ..State::default() };
        }
        self.tell(Event::Scan { name: convert::name(&root), path: root.display().to_string() });
        self.tell(Event::Progress { doing: "Scanning", count: 0, total: 0 });
        self.spawn(move |app| {
            // list every song at once; the verdicts follow one by one
            for path in convert::find_flacs(&root) {
                if app.stop.load(Relaxed) {
                    return;
                }
                let mut state = lock(&app.state);
                let song = Song::new(state.songs.len(), path, &root);
                state.songs.push(song.clone());
                app.tell(Event::Song(song));
            }
            let ids: Vec<usize> = (0..lock(&app.state).songs.len()).collect();
            app.work(Some("Scanning"), &ids, verdict::judge, |song, result| {
                (song.verdict, song.reason) = result.unwrap_or_else(|e| (Verdict::Error, say(&e)));
                song.new = true;
            });
            app.done(false, format!("Scanned {}, nothing has been changed", many(ids.len())), Vec::new());
        });
    }

    pub fn keep(&self, ids: &[usize]) {
        let ids = self.claim(ids, |_| true);
        for id in &ids {
            self.settle(*id, |song| song.decide(Verdict::Kept, "You chose to keep this FLAC".into()));
        }
        self.done(true, format!("Kept {}, nothing has been changed", many(ids.len())), Vec::new());
    }

    /// Never bins the FLAC of a ticked original, however many are converted.
    pub fn convert_many(self: &Arc<App>, ids: &[usize]) {
        if self.start_big("Converting") {
            let ids = self.claim(ids, |song| matches!(song.verdict, Verdict::Fake | Verdict::Check));
            self.decide(Some("Converting"), ids, Verdict::Converted, convert::replace);
        }
    }

    /// The page asks first when the song looks original.
    pub fn convert_one(self: &Arc<App>, id: usize) {
        let ids = self.claim(&[id], Song::has_flac);
        self.decide(None, ids, Verdict::Converted, convert::replace);
    }

    pub fn delete(self: &Arc<App>, id: usize) {
        let ids = self.claim(&[id], Song::has_flac);
        self.decide(None, ids, Verdict::Deleted, |path, root| Ok(format!("FLAC moved to {}, no MP3 made", convert::remove(path, root)?)));
    }

    fn decide(self: &Arc<App>, big: Option<&'static str>, ids: Vec<usize>, verdict: Verdict, job: fn(&Path, &Path) -> Result<String>) {
        let root = lock(&self.state).root.clone();
        self.spawn(move |app| {
            let failed = AtomicUsize::new(0);
            let settled = app.work(
                big,
                &ids,
                |path| job(path, &root),
                |song, result| match result {
                    Ok(what) => song.decide(verdict, what),
                    Err(e) => {
                        failed.fetch_add(1, Relaxed);
                        song.decide(Verdict::Error, say(&e));
                    }
                },
            );
            let failed = failed.into_inner();
            let mut status = format!("{verdict:?} {}", many(settled - failed));
            if failed > 0 {
                status += &format!(", {failed} failed, see Errors");
            }
            app.done(big.is_none(), status, Vec::new());
        });
    }

    /// Says what is wrong with the chosen folder, if anything.
    pub fn library(self: &Arc<App>, ids: &[usize], library: PathBuf) -> Result<()> {
        const DOING: &str = "Adding to MP3 library";
        let root = lock(&self.state).root.clone();
        if library.canonicalize()? == root.canonicalize()? {
            bail!("Choose a different folder from the one you scanned.");
        }
        if !self.start_big(DOING) {
            return Ok(());
        }
        let ids = self.claim(ids, |_| true);
        self.spawn(move |app| {
            let (added, there, failed) = (AtomicUsize::new(0), AtomicUsize::new(0), Mutex::new(Vec::new()));
            app.work(
                Some(DOING),
                &ids,
                |path| convert::add_to_library(path, &root, &library),
                |song, result| {
                    song.problem.clear();
                    match result {
                        Ok(true) => _ = added.fetch_add(1, Relaxed),
                        Ok(false) => _ = there.fetch_add(1, Relaxed),
                        Err(e) => {
                            song.problem = format!("Not added to the MP3 library: {}", say(&e));
                            lock(&failed).push(song.id);
                        }
                    }
                },
            );
            let (there, failed) = (there.into_inner(), lock(&failed).clone());
            let mut status = format!("Added {} to {}", many(added.into_inner()), convert::name(&library));
            if there > 0 {
                status += &format!(", {there} already there");
            }
            if !failed.is_empty() {
                status += &format!(", {} failed and still ticked", failed.len());
            }
            app.done(false, status, failed);
        });
        Ok(())
    }

    /// The song's own front cover, as it is in the file. Empty if it has none.
    pub fn cover(&self, id: usize) -> Vec<u8> {
        let flac = self.song(id).and_then(|song| Flac::read(&song.path, true));
        let mut pictures = flac.map(|f| f.pictures).unwrap_or_default();
        let front = pictures.iter().position(|p| p.kind == 3).unwrap_or(0);
        if pictures.is_empty() { Vec::new() } else { pictures.swap_remove(front).data }
    }

    /// The file to listen to: the FLAC, or the MP3 that took its place.
    pub fn audio(&self, id: usize) -> Result<PathBuf> {
        let song = self.song(id)?;
        match song.verdict {
            Verdict::Deleted => bail!("This song was deleted"),
            Verdict::Converted => Ok(song.path.with_extension("mp3")),
            _ => Ok(song.path),
        }
    }

    /// Two little-endian f32 in kHz, the top of the picture and where the treble stops (or 0), then one byte per pixel.
    pub fn spectrum(&self, id: usize, width: usize, height: usize) -> Result<Vec<u8>> {
        let song = self.song(id)?;
        if !song.has_flac() {
            bail!("The FLAC is no longer in this folder");
        }
        let spectrum = Spectrum::read(&song.path, &Flac::read(&song.path, false)?, 4)?;
        let Some(picture) = spectrum.picture(width.clamp(1, 4000), height.clamp(1, 4000)) else { bail!("Too short to draw") };
        let cutoff = if let Treble::StopsAt(khz, _) = spectrum.treble() { khz } else { 0.0 };
        Ok([&(spectrum.top() as f32).to_le_bytes()[..], &(cutoff as f32).to_le_bytes(), &picture].concat())
    }

    fn song(&self, id: usize) -> Result<Song> {
        lock(&self.state).songs.get(id).cloned().ok_or_else(|| anyhow!("This song is no longer in the list"))
    }

    fn tell(&self, event: Event) {
        _ = self.tell.send(event); // fails only when the window is gone
    }

    fn done(&self, alone: bool, status: String, failed: Vec<usize>) {
        if !alone {
            lock(&self.state).busy = false;
        }
        self.tell(Event::Done { alone, status, failed });
    }

    /// Only one big job runs at a time. One song on its own can be dealt with beside it.
    fn start_big(&self, doing: &'static str) -> bool {
        let mut state = lock(&self.state);
        if state.busy {
            return false;
        }
        state.busy = true;
        self.tell(Event::Progress { doing, count: 0, total: 0 });
        true
    }

    /// Take the wanted songs that are judged and in no other job's hands. `settle` gives each one back.
    fn claim(&self, ids: &[usize], wanted: impl Fn(&Song) -> bool) -> Vec<usize> {
        let mut state = lock(&self.state);
        let State { songs, held, .. } = &mut *state;
        ids.iter()
            .copied()
            .filter(|id| songs.get(*id).is_some_and(|s| s.verdict != Verdict::Waiting && wanted(s)) && held.insert(*id))
            .collect()
    }

    fn settle(&self, id: usize, change: impl FnOnce(&mut Song)) {
        let mut state = lock(&self.state);
        let song = &mut state.songs[id];
        song.new = false;
        change(song);
        self.tell(Event::Song(song.clone()));
        state.held.remove(&id);
    }

    fn spawn(self: &Arc<App>, work: impl FnOnce(&App) + Send + 'static) {
        let app = self.clone();
        let mut jobs = lock(&self.jobs);
        jobs.retain(|job| !job.is_finished());
        jobs.push(thread::spawn(move || work(&app)));
    }

    /// Run `job` on the file of every song, four at a time, and `settle` each with its result. Says how many were settled.
    fn work<T>(
        &self,
        doing: Option<&'static str>,
        ids: &[usize],
        job: impl Fn(&Path) -> Result<T> + Sync,
        settle: impl Fn(&mut Song, Result<T>) + Sync,
    ) -> usize {
        let (next, settled) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let worker = || {
            while let Some(&id) = ids.get(next.fetch_add(1, Relaxed)).filter(|_| !self.stop.load(Relaxed)) {
                self.tell(Event::Working { id });
                let result = self.song(id).and_then(|song| {
                    // a song that trips a bug becomes an error instead of a job that never ends
                    catch_unwind(AssertUnwindSafe(|| job(&song.path)))
                        .unwrap_or_else(|_| Err(anyhow!("Something unexpected is wrong with this file")))
                });
                self.settle(id, |song| settle(song, result));
                let count = settled.fetch_add(1, Relaxed) + 1;
                if let Some(doing) = doing {
                    self.tell(Event::Progress { doing, count, total: ids.len() });
                }
            }
        };
        let workers = thread::available_parallelism().map_or(1, usize::from).min(4).min(ids.len());
        thread::scope(|scope| (0..workers).for_each(|_| _ = scope.spawn(worker)));
        settled.into_inner()
    }
}

impl Song {
    /// What the list shows. A damaged file still gets its name.
    fn new(id: usize, path: PathBuf, root: &Path) -> Song {
        let folder = path.parent().and_then(|p| p.strip_prefix(root).ok()).filter(|p| !p.as_os_str().is_empty());
        let mut song = Song {
            id,
            file: convert::name(&path),
            folder: folder.map_or_else(|| convert::name(root), |p| p.display().to_string()),
            title: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            artist: String::new(),
            album: String::new(),
            length: 0.0,
            meta: String::new(),
            verdict: Verdict::Waiting,
            reason: String::new(),
            problem: String::new(),
            new: false,
            path,
        };
        if let Ok(flac) = Flac::read(&song.path, false) {
            for (key, to) in [("TITLE", &mut song.title), ("ARTIST", &mut song.artist), ("ALBUM", &mut song.album)] {
                let values = flac.values(key);
                if !values.is_empty() {
                    *to = values.join(", ");
                }
            }
            song.length = flac.seconds();
            let size = song.path.metadata().map_or(0.0, |m| m.len() as f64 / 1e6);
            song.meta = format!("{} kHz, {}-bit, {size:.1} MB", f64::from(flac.rate) / 1000.0, flac.bits);
        }
        song
    }

    fn decide(&mut self, verdict: Verdict, reason: String) {
        (self.verdict, self.reason) = (verdict, reason);
        self.problem.clear();
    }

    fn has_flac(&self) -> bool {
        !matches!(self.verdict, Verdict::Converted | Verdict::Deleted)
    }
}

/// The songs stay usable even if some thread panicked while it had them.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn many(count: usize) -> String {
    if count == 1 { "1 song".into() } else { format!("{count} songs") }
}

/// The problem and its cause, in one sentence.
pub fn say(error: &anyhow::Error) -> String {
    format!("{error:#}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Folder, noise, run};

    /// Everything up to the end of the job.
    fn wait(events: &Receiver<Event>) -> (Vec<Song>, String) {
        let mut songs = Vec::new();
        for event in events {
            match event {
                Event::Song(song) => songs.push(song),
                Event::Done { status, .. } => return (songs, status),
                _ => {}
            }
        }
        panic!("the job never ended");
    }

    #[test]
    fn a_folder_from_scan_to_library() {
        let folder = Folder::new("app");
        let (root, library) = (folder.join("music"), folder.join("library"));
        noise(&root.join("b/real.flac"), 10);
        run(&["-i", root.join("b/real.flac").to_str().unwrap(), "-b:a", "128k"], &folder.join("x.mp3"));
        run(&["-i", folder.join("x.mp3").to_str().unwrap(), "-metadata", "title=T", "-metadata", "artist=A"], &root.join("fake.flac"));
        std::fs::write(root.join("broken.flac"), "x").unwrap();
        std::fs::create_dir_all(&library).unwrap();

        let (app, events) = App::new();
        app.scan(root.clone());
        app.convert_one(1); // not judged yet, so refused
        app.scan(folder.join("library")); // one scan at a time
        let (_, status) = wait(&events);
        let status = if status.starts_with("Converted 0") {
            wait(&events).1
        } else {
            _ = wait(&events);
            status
        };
        assert_eq!(status, "Scanned 3 songs, nothing has been changed");
        let song = |id: usize| app.song(id).unwrap();
        assert_eq!((song(0).verdict, song(1).verdict, song(2).verdict), (Verdict::Error, Verdict::Fake, Verdict::Original));
        assert_eq!((&*song(1).title, &*song(1).artist, &*song(1).folder, &*song(2).folder), ("T", "A", "music", "b"));
        assert_eq!(&*song(0).title, "broken");
        assert!(song(1).meta.starts_with("44.1 kHz, 24-bit, "), "{}", song(1).meta);
        assert!(app.spectrum(1, 40, 30).unwrap().len() == 8 + 40 * 30 && app.spectrum(0, 40, 30).is_err() && app.cover(1).is_empty());

        app.convert_many(&[2, 0]);
        assert_eq!(wait(&events).1, "Converted 0 songs", "many never touches an original or an error");
        assert!(app.library(&[1], root.clone()).is_err());
        app.library(&[0, 1, 2], library.clone()).unwrap();
        let (songs, status) = wait(&events);
        assert_eq!(status, "Added 2 songs to library, 1 failed and still ticked");
        assert!(songs.iter().any(|s| s.id == 0 && s.problem.contains("not a valid FLAC")));
        assert!(library.join("fake.mp3").exists() && library.join("b/real.mp3").exists() && root.join("fake.flac").exists());

        app.keep(&[2]);
        assert_eq!(wait(&events).1, "Kept 1 song, nothing has been changed");
        std::fs::write(root.join("fake.mp3"), "mine").unwrap();
        app.convert_one(1);
        let (songs, status) = wait(&events);
        assert_eq!((songs[0].verdict, &*status), (Verdict::Error, "Converted 0 songs, 1 failed, see Errors"));
        assert!(root.join("fake.flac").exists());
        assert_eq!((app.audio(1).unwrap(), app.audio(9).is_err()), (root.join("fake.flac"), true));
        assert!(app.can_scan(), "every song was given back");
        app.finish();
        app.convert_one(1);
        assert_eq!(wait(&events).1, "Converted 0 songs", "nothing new starts while the window closes");
    }
}
