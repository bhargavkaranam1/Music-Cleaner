//! Packs FFmpeg into the app, so it stays one file to share.
use std::{env, fs, io, path::Path};

fn main() {
    let source = if env::var_os("CARGO_CFG_WINDOWS").is_some() { "ffmpeg/ffmpeg.exe" } else { "ffmpeg/ffmpeg" };
    println!("cargo:rerun-if-changed={source}");
    let mut input = fs::File::open(source).unwrap_or_else(|e| panic!("{source}: {e}. See README, \"Build it yourself\""));
    let target = Path::new(&env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("ffmpeg.gz");
    let mut output = flate2::write::GzEncoder::new(fs::File::create(target).expect("OUT_DIR is writable"), flate2::Compression::best());
    let size = io::copy(&mut input, &mut output).expect("FFmpeg can be packed");
    output.finish().expect("FFmpeg can be packed");
    println!("cargo:rustc-env=FFMPEG_SIZE={size}");
    tauri_build::build()
}
