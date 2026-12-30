//! The window. The page in `ui` draws the songs; `app` owns them.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod codec;
mod convert;
mod ffmpeg;
#[cfg(test)]
mod fixtures;
mod flac;
mod id3;
mod spectrum;
mod stream;
mod verdict;

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{Arc, Mutex, PoisonError, mpsc::Receiver},
    thread,
    time::Duration,
};

use anyhow::{Context, Result};
use rfd::AsyncFileDialog;
use tauri::{
    Manager, RunEvent, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    http::{Response, StatusCode},
    ipc,
    webview::Color,
};

use app::{App, Event, say};

type Songs<'a> = State<'a, Arc<App>>;
struct Events(Mutex<Option<Receiver<Event>>>);

/// The page calls this once, when it is ready to hear what happens.
#[tauri::command]
fn listen(events: State<Events>, page: ipc::Channel<Vec<Event>>) {
    let Some(events) = events.0.lock().unwrap_or_else(PoisonError::into_inner).take() else { return };
    thread::spawn(move || {
        while let Ok(first) = events.recv() {
            // a folder of thousands is listed at once: send what is waiting in one go
            _ = page.send([first].into_iter().chain(events.try_iter()).collect());
        }
    });
}

#[tauri::command]
async fn choose(app: Songs<'_>, window: WebviewWindow) -> Result<(), ()> {
    if app.can_scan()
        && let Some(folder) = pick(&window, "music").await
    {
        app.scan(folder);
    }
    Ok(())
}

#[tauri::command]
fn keep(app: Songs, ids: Vec<usize>) {
    app.keep(&ids);
}

#[tauri::command]
fn convert_many(app: Songs, ids: Vec<usize>) {
    app.convert_many(&ids);
}

#[tauri::command]
fn convert_one(app: Songs, id: usize) {
    app.convert_one(id);
}

#[tauri::command]
fn delete(app: Songs, id: usize) {
    app.delete(id);
}

#[tauri::command]
async fn library(app: Songs<'_>, window: WebviewWindow, ids: Vec<usize>) -> Result<(), String> {
    match pick(&window, "library").await {
        Some(folder) => app.library(&ids, folder).map_err(|e| say(&e)),
        None => Ok(()),
    }
}

#[tauri::command(async)]
fn cover(app: Songs, id: usize) -> ipc::Response {
    ipc::Response::new(app.cover(id))
}

#[tauri::command(async)]
fn spectrum(app: Songs, id: usize, width: usize, height: usize) -> Result<ipc::Response, String> {
    app.spectrum(id, width, height).map(ipc::Response::new).map_err(|e| say(&e))
}

/// Ask for a folder. The window test cannot click a system dialog, so it names the folders beforehand.
async fn pick(window: &WebviewWindow, test_folder: &str) -> Option<PathBuf> {
    if cfg!(debug_assertions)
        && let Some(folder) = env::var_os("MUSIC_CLEANER_TEST")
    {
        return Some(Path::new(&folder).join(test_folder));
    }
    Some(AsyncFileDialog::new().set_parent(window).pick_folder().await?.path().to_owned())
}

fn open_window(app: &tauri::App) -> Result<()> {
    let _window = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
        .title("Music Cleaner")
        .inner_size(1320.0, 840.0)
        .min_inner_size(1180.0, 700.0)
        .center()
        .background_color(Color(0x0e, 0x0e, 0x0f, 0xff)) // the page's own, so nothing flashes while it loads
        .theme(Some(tauri::Theme::Dark))
        .browser_accelerator_keys(cfg!(debug_assertions)) // F5 would throw the list away
        .build()?;
    #[cfg(windows)]
    {
        use windows::Win32::{Foundation::HWND, Graphics::Dwm};
        let color = 0x000f_0e0e_u32; // the same colour for the title bar, as BGR
        // SAFETY: the window is open and `color` is the four bytes this attribute expects. Windows 10 refuses it, which is fine.
        _ = unsafe { Dwm::DwmSetWindowAttribute(HWND(_window.hwnd()?.0), Dwm::DWMWA_CAPTION_COLOR, (&raw const color).cast(), 4) };
    }
    Ok(())
}

/// Prove that a packaged app can start, scan, convert and bin. Works on a copy and writes the outcome next to the song.
fn self_test(window: &tauri::AppHandle, song: &Path) -> Result<String> {
    let heard = || window.state::<Events>().0.lock().unwrap_or_else(PoisonError::into_inner).is_none();
    (0..300)
        .find(|_| {
            heard() || {
                thread::sleep(Duration::from_millis(100));
                false
            }
        })
        .context("the page did not start")?;
    let folder = env::temp_dir().join(format!("music-cleaner-{}", std::process::id()));
    fs::create_dir_all(&folder)?;
    let copy = folder.join("Music Cleaner self-test.flac");
    let outcome = fs::copy(song, &copy).map_err(Into::into).and_then(|_| {
        let (verdict, _) = verdict::judge(&copy)?;
        Ok(format!("ok: {verdict:?}; {}", convert::replace(&copy, &folder)?))
    });
    fs::remove_dir_all(&folder)?;
    outcome
}

fn run() -> Result<i32> {
    let test = env::args_os().nth(1).filter(|a| a == "--self-test").and_then(|_| env::args_os().nth(2)).map(PathBuf::from);
    let (songs, events) = App::new();
    let window = tauri::Builder::default()
        .manage(songs.clone())
        .manage(Events(Mutex::new(Some(events))))
        .invoke_handler(tauri::generate_handler![listen, choose, keep, convert_many, convert_one, delete, library, cover, spectrum])
        // song://localhost/12.flac is the file of song 12; the page cannot name any other
        .register_asynchronous_uri_scheme_protocol("song", |context, request, page| {
            let songs = context.app_handle().state::<Arc<App>>().inner().clone();
            thread::spawn(move || {
                let id = request.uri().path().trim_start_matches('/').split('.').next().and_then(|id| id.parse().ok());
                let range = request.headers().get("range").and_then(|r| r.to_str().ok());
                let answer = id.and_then(|id| songs.audio(id).ok()).and_then(|path| stream::answer(&path, range).ok());
                page.respond(answer.unwrap_or_else(|| {
                    let mut missing = Response::new(Vec::new());
                    *missing.status_mut() = StatusCode::NOT_FOUND;
                    missing
                }));
            });
        })
        .setup(move |app| {
            let ready = app.path().app_local_data_dir().map_err(Into::into).and_then(|folder| ffmpeg::unpack(&folder.join("ffmpeg")));
            if let Err(e) = ready.and_then(|()| open_window(app)) {
                could_not_start(&e); // Tauri would only panic, which nobody sees in a window
                std::process::exit(1);
            }
            if let Some(song) = test {
                let window = app.handle().clone();
                thread::spawn(move || {
                    let outcome = self_test(&window, &song).unwrap_or_else(|e| format!("failed: {}", say(&e)));
                    let written = fs::write(song.with_extension("txt"), &outcome);
                    window.exit(i32::from(written.is_err() || !outcome.starts_with("ok")));
                });
            }
            Ok(())
        })
        .build(tauri::generate_context!())?;
    Ok(window.run_return(move |_, event| {
        if let RunEvent::Exit = event {
            songs.finish();
        }
    }))
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code as u8),
        Err(e) => {
            could_not_start(&e);
            ExitCode::FAILURE
        }
    }
}

fn could_not_start(error: &anyhow::Error) {
    let advice = if cfg!(windows) { "\n\nIf this keeps happening, install Microsoft Edge WebView2 from Microsoft's website." } else { "" };
    rfd::MessageDialog::new().set_title("Music Cleaner could not start").set_description(format!("{}{advice}", say(error))).show();
}
