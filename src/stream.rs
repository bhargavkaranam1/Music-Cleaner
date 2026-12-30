//! Hands a song to the page's player piece by piece. The file is open only for a moment, so it can still be binned.
use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::Path,
};

use anyhow::Result;
use tauri::http::{Response, StatusCode, header};

use crate::flac;

const PIECE: u64 = 1 << 20;

/// `range` is the header of that name. The player asks for more until it has what it needs.
pub fn answer(path: &Path, range: Option<&str>) -> Result<Response<Vec<u8>>> {
    let mut file = BufReader::new(File::open(path)?);
    let is_mp3 = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp3"));
    let kind = if is_mp3 { "audio/mpeg" } else { "audio/flac" };
    // the player gets `front` and then the file from `sound` on
    let (front, sound) = if is_mp3 { (Vec::new(), 0) } else { flac::bare_start(&mut file)? };
    let front_size = front.len() as u64;
    let size = front_size + file.get_ref().metadata()?.len().saturating_sub(sound);
    // song numbers start again with every scan, so nothing may be remembered
    let response = Response::builder()
        .header(header::CONTENT_TYPE, kind)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::ACCEPT_RANGES, "bytes");
    let (response, start, end) = match range.map(|r| piece(r, size)) {
        None => (response, 0, size),
        Some(Some((start, end))) => {
            let place = format!("bytes {start}-{}/{size}", end - 1);
            (response.status(StatusCode::PARTIAL_CONTENT).header(header::CONTENT_RANGE, place), start, end)
        }
        Some(None) => {
            let response = response.status(StatusCode::RANGE_NOT_SATISFIABLE).header(header::CONTENT_RANGE, format!("bytes */{size}"));
            (response, 0, 0)
        }
    };
    let mut body = front[start.min(front_size) as usize..end.min(front_size) as usize].to_vec();
    file.seek(SeekFrom::Start(sound + start.saturating_sub(front_size)))?;
    file.take(end - start - body.len() as u64).read_to_end(&mut body)?;
    Ok(response.body(body)?)
}

/// From where up to where (not included) to read. None when the file has nothing there.
fn piece(range: &str, size: u64) -> Option<(u64, u64)> {
    let (start, last) = range.strip_prefix("bytes=")?.split_once('-')?;
    let (start, end) = match (start.parse().ok(), last.parse::<u64>().ok()) {
        (Some(start), last) => (start, last.map_or(size, |l| l.saturating_add(1).min(size))),
        (None, Some(count)) => (size.saturating_sub(count), size),
        (None, None) => return None,
    };
    (start < end).then_some((start, end.min(start + PIECE)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_stay_inside_the_file() {
        assert_eq!(piece("bytes=0-", 10), Some((0, 10)));
        assert_eq!(piece("bytes=2-5", 10), Some((2, 6)));
        assert_eq!(piece("bytes=9-99", 10), Some((9, 10)));
        assert_eq!(piece("bytes=-4", 10), Some((6, 10)));
        assert_eq!(piece("bytes=5-", 5 + 3 * PIECE), Some((5, 5 + PIECE)));
        for wrong in ["bytes=10-", "bytes=5-2", "bytes=-", "bytes=-0", "x"] {
            assert_eq!(piece(wrong, 10), None, "{wrong}");
        }
        assert_eq!(piece("bytes=0-", 0), None);
    }

    #[test]
    fn a_piece_says_where_it_belongs() {
        let folder = crate::fixtures::Folder::new("stream");
        let song = folder.join("a.mp3");
        std::fs::write(&song, "0123456789").unwrap();
        let part = answer(&song, Some("bytes=3-4")).unwrap();
        assert_eq!(
            (part.status().as_u16(), &part.headers()["content-range"], &**part.body()),
            (206, &"bytes 3-4/10".parse().unwrap(), &b"34"[..])
        );
        assert_eq!(answer(&song, None).unwrap().body(), b"0123456789");
        assert_eq!(answer(&song, Some("bytes=10-")).unwrap().status().as_u16(), 416);
    }

    #[test]
    fn a_flac_is_sent_without_its_cover_in_any_pieces() {
        let folder = crate::fixtures::Folder::new("bare");
        let song = folder.join("a.flac");
        crate::fixtures::noise(&song, 2);
        crate::fixtures::tag(&song, &["title=T"], &[(3, "", &[b'x'; 5000])]);
        let whole = answer(&song, None).unwrap().into_body();
        assert!(whole.len() as u64 <= std::fs::metadata(&song).unwrap().len() - 5000);
        for cut in [1, 42, 43, 5000] {
            let ask = |range: String| answer(&song, Some(&range)).unwrap().into_body();
            assert!([ask(format!("bytes=0-{}", cut - 1)), ask(format!("bytes={cut}-"))].concat() == whole, "cut at {cut}");
        }
        let bare = folder.join("b.flac");
        std::fs::write(&bare, whole).unwrap();
        let sound = |path: &Path| {
            let mut all = Vec::new();
            crate::ffmpeg::decode(path, 1, 2, None, 64, |block| all.extend_from_slice(block)).unwrap();
            all
        };
        assert!(sound(&bare).len() > 170_000 && sound(&bare) == sound(&song), "the sound is untouched");
    }
}
