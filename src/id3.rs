//! ID3v2.4 tags as raw frames, so whatever is read is written back byte for byte.
use std::io::{Read, Seek, SeekFrom};

use anyhow::{Result, bail};

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub id: [u8; 4],
    pub body: Vec<u8>,
}

const UTF8: u8 = 3;

/// A text frame. Several values are separated by a zero byte.
pub fn text(id: &[u8; 4], values: &[&str]) -> Frame {
    Frame { id: *id, body: [&[UTF8], values.join("\0").as_bytes()].concat() }
}

/// A named text, for whatever has no frame of its own.
pub fn named_text(name: &str, values: &[&str]) -> Frame {
    Frame { id: *b"TXXX", body: [&[UTF8], name.as_bytes(), &[0], values.join("\0").as_bytes()].concat() }
}

/// A comment (COMM) or lyrics (USLT).
pub fn long_text(id: &[u8; 4], value: &str) -> Frame {
    Frame { id: *id, body: [&[UTF8], b"XXX\0".as_slice(), value.as_bytes()].concat() }
}

pub fn picture(kind: u8, mime: &str, description: &str, data: &[u8]) -> Frame {
    Frame { id: *b"APIC", body: [&[UTF8], mime.as_bytes(), &[0, kind], description.as_bytes(), &[0], data].concat() }
}

/// Bytes taken by an ID3 block at the start of the file, 0 if there is none. Leaves the position anywhere.
pub fn size_in_front(file: &mut (impl Read + Seek)) -> Result<u64> {
    let mut head = Vec::new();
    file.seek(SeekFrom::Start(0))?;
    file.take(10).read_to_end(&mut head)?;
    Ok(match head[..] {
        [b'I', b'D', b'3', _, _, flags, a, b, c, d] => {
            10 + u64::from(from_synchsafe([a, b, c, d])) + if flags & 0x10 != 0 { 10 } else { 0 }
        }
        _ => 0,
    })
}

/// The frames at the start of a file. An error when some of them could not be carried over unchanged.
pub fn read(file: &mut (impl Read + Seek)) -> Result<Vec<Frame>> {
    let size = size_in_front(file)?;
    let mut tag = Vec::new();
    file.seek(SeekFrom::Start(0))?;
    file.take(size).read_to_end(&mut tag)?;
    let Some((head, mut rest)) = tag.split_at_checked(10) else { return Ok(Vec::new()) };
    let (version, flags) = (head[3], head[5]);
    // the flags stand for scrambled bytes, an extra header or a footer; nobody writes those in front of a FLAC
    if !matches!(version, 3 | 4) || flags != 0 {
        bail!("Has an unusual ID3 block, whose tags could get lost");
    }
    let mut frames = Vec::new();
    while let Some((head, body)) = rest.split_at_checked(10).filter(|(head, _)| head[0] != 0) {
        let size = [head[4], head[5], head[6], head[7]];
        let size = if version == 4 { from_synchsafe(size) } else { u32::from_be_bytes(size) } as usize;
        let Some((body, after)) = body.split_at_checked(size) else { bail!("Has a damaged ID3 block") };
        if head[9] != 0 {
            bail!("Has an unusual ID3 block, whose tags could get lost"); // compressed or encrypted
        }
        frames.push(Frame { id: [head[0], head[1], head[2], head[3]], body: body.to_vec() });
        rest = after;
    }
    Ok(frames)
}

/// The whole tag, ready to go in front of the audio.
pub fn write(frames: &[Frame]) -> Result<Vec<u8>> {
    let mut tag = b"ID3\x04\0\0\0\0\0\0".to_vec();
    for Frame { id, body } in frames {
        tag.extend(id);
        tag.extend(to_synchsafe(body.len())?);
        tag.extend([0, 0]);
        tag.extend(body);
    }
    let size = to_synchsafe(tag.len() - 10)?;
    tag[6..10].copy_from_slice(&size);
    Ok(tag)
}

fn from_synchsafe(bytes: [u8; 4]) -> u32 {
    bytes.iter().fold(0, |size, b| size << 7 | u32::from(b & 0x7f))
}

fn to_synchsafe(size: usize) -> Result<[u8; 4]> {
    if size >= 1 << 28 {
        bail!("The tags are too big for an MP3");
    }
    Ok([21, 14, 7, 0].map(|shift| (size >> shift & 0x7f) as u8))
}
