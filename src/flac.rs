//! Reads the metadata of a FLAC file. Nothing here writes.
use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::Path,
};

use anyhow::{Context, Result};

use crate::id3;

#[derive(Default)]
pub struct Flac {
    pub rate: u32,
    pub bits: u8,
    pub samples: u64,
    /// Upper-case names, in the order of the file, empty values left out.
    pub tags: Vec<(String, String)>,
    pub pictures: Vec<Picture>,
    pub has_cue_sheet: bool,
}

pub struct Picture {
    pub kind: u8,
    pub mime: String,
    pub description: String,
    pub data: Vec<u8>,
}

impl Flac {
    pub fn read(path: &Path, with_pictures: bool) -> Result<Flac> {
        let mut file = BufReader::new(File::open(path)?);
        parse(&mut file, with_pictures)?.context("This is not a valid FLAC file")
    }

    pub fn seconds(&self) -> f64 {
        self.samples as f64 / self.rate as f64
    }

    pub fn values(&self, name: &str) -> Vec<&str> {
        self.tags.iter().filter(|(key, _)| key == name).map(|(_, value)| value.as_str()).collect()
    }
}

/// The start of a FLAC with only what a player needs, and where its sound begins in the file. Players can refuse a
/// whole song over its cover, for example when that does not say what kind of picture it is.
pub fn bare_start(file: &mut (impl Read + Seek)) -> Result<(Vec<u8>, u64)> {
    let start = id3::size_in_front(file)?;
    file.seek(SeekFrom::Start(start))?;
    let (mut bare, mut last) = (take::<4>(file)?.filter(|b| b == b"fLaC").context("This is not a valid FLAC file")?.to_vec(), 4);
    loop {
        let head = take::<4>(file)?.context("This is not a valid FLAC file")?;
        let size = u32::from_be_bytes([0, head[1], head[2], head[3]]);
        if matches!(head[0] & 0x7f, 0 | 3) {
            last = bare.len(); // the format, or places to jump to
            bare.extend([head[0] & 0x7f, head[1], head[2], head[3]]);
            file.take(size.into()).read_to_end(&mut bare)?;
        } else {
            file.seek(SeekFrom::Current(size.into()))?;
        }
        if head[0] & 0x80 != 0 {
            *bare.get_mut(last).context("This is not a valid FLAC file")? |= 0x80;
            return Ok((bare, file.stream_position()?));
        }
    }
}

/// None when it is not a FLAC, or its metadata is damaged.
fn parse(file: &mut (impl Read + Seek), with_pictures: bool) -> Result<Option<Flac>> {
    let start = id3::size_in_front(file)?; // some downloaders put an ID3 block in front
    file.seek(SeekFrom::Start(start))?;
    let Some(b"fLaC") = take(file)?.as_ref() else { return Ok(None) };
    let mut flac = Flac::default();
    loop {
        let Some([kind, size @ ..]) = take::<4>(file)? else { return Ok(None) };
        let size = u32::from_be_bytes([0, size[0], size[1], size[2]]);
        let is_picture = kind & 0x7f == 6;
        if matches!(kind & 0x7f, 0 | 4) || is_picture && with_pictures {
            let mut body = Vec::new();
            file.take(size.into()).read_to_end(&mut body)?;
            let mut body = Fields(&body);
            let known = match kind & 0x7f {
                0 => format(&mut body, &mut flac),
                4 => tags(&mut body, &mut flac.tags),
                _ => picture(&mut body).map(|p| flac.pictures.push(p)),
            };
            if known.is_none() {
                return Ok(None);
            }
        } else {
            flac.has_cue_sheet |= kind & 0x7f == 5;
            file.seek(SeekFrom::Current(size.into()))?;
        }
        if kind & 0x80 != 0 {
            return Ok((flac.rate > 0).then_some(flac));
        }
    }
}

fn take<const N: usize>(file: &mut impl Read) -> Result<Option<[u8; N]>> {
    let mut bytes = [0; N];
    Ok(match file.read_exact(&mut bytes) {
        Ok(()) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => None,
        Err(e) => return Err(e.into()),
    })
}

/// Takes fields off the front of a block. None when the block is shorter than it claims.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(head)
    }
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.bytes(N)?.try_into().ok()
    }
    fn big(&mut self) -> Option<u32> {
        self.array().map(u32::from_be_bytes)
    }
    fn little(&mut self) -> Option<usize> {
        self.array().map(|b| u32::from_le_bytes(b) as usize)
    }
    fn text(&mut self, size: usize) -> Option<String> {
        self.bytes(size).map(|b| String::from_utf8_lossy(b).into_owned())
    }
}

fn format(body: &mut Fields, flac: &mut Flac) -> Option<()> {
    body.bytes(10)?;
    let packed = body.array().map(u64::from_be_bytes)?; // 20 bits rate, 3 channels - 1, 5 bits - 1, 36 samples
    flac.rate = (packed >> 44) as u32;
    flac.bits = (packed >> 36 & 31) as u8 + 1;
    flac.samples = packed & 0xf_ffff_ffff;
    Some(())
}

fn tags(body: &mut Fields, tags: &mut Vec<(String, String)>) -> Option<()> {
    let vendor = body.little()?;
    body.bytes(vendor)?;
    for number in 0..body.little()? {
        let size = body.little()?;
        let comment = body.text(size)?;
        let (key, value) = match comment.split_once('=') {
            Some((key, value)) => (key.to_uppercase(), value.to_owned()),
            None => (format!("UNKNOWN{number}"), comment),
        };
        if !value.is_empty() {
            tags.push((key, value));
        }
    }
    Some(())
}

fn picture(body: &mut Fields) -> Option<Picture> {
    let kind = body.big()? as u8;
    let size = body.big()? as usize;
    let mut mime = body.text(size)?;
    let size = body.big()? as usize;
    let description = body.text(size)?;
    body.bytes(16)?; // width, height, depth, colours
    let size = body.big()? as usize;
    let data = body.bytes(size)?.to_vec();
    if mime.is_empty() {
        // some downloaders forget it, and players then skip the cover
        mime = if data.starts_with(b"\x89PNG") { "image/png" } else { "image/jpeg" }.into();
    }
    Some(Picture { kind, mime, description, data })
}
