//! The names of an MP4's audio tracks, which mpv does not always report as titles: `hdlr` boxes, where Lag's muxer
//! (and FFmpeg's) writes them. Only the file's table of contents is read, never the media.
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// More than any real `moov`; a broken size must not ask for gigabytes.
const LONGEST_MOOV: u64 = 256 << 20;

/// (kind, header length, whole length); a length of 0 = up to the end.
fn header(data: &[u8]) -> Option<([u8; 4], u64, u64)> {
    let size = u32::from_be_bytes(*data.first_chunk::<4>()?) as u64;
    let kind = *data.get(4..)?.first_chunk::<4>()?;
    Some(match size {
        1 => (kind, 16, u64::from_be_bytes(*data.get(8..)?.first_chunk::<8>()?)),
        _ => (kind, 8, size),
    })
}

/// The boxes directly inside `data`.
fn boxes(mut data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let (kind, head, size) = header(data)?;
        let size = if size == 0 { data.len() } else { usize::try_from(size).ok()? };
        let body = data.get(head as usize..size)?;
        data = &data[size..];
        Some((kind, body))
    })
}

fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data).find(|(k, _)| k == kind).map(|(_, body)| body)
}

fn moov(file: &mut File) -> Option<Vec<u8>> {
    let len = file.metadata().ok()?.len();
    let mut at = 0;
    while at + 8 <= len {
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut head = Vec::new();
        file.by_ref().take(16).read_to_end(&mut head).ok()?;
        let (kind, header, size) = header(&head)?;
        let size = if size == 0 { len - at } else { size };
        let body = size.checked_sub(header)?;
        if &kind == b"moov" {
            if body > LONGEST_MOOV.min(len) {
                return None;
            }
            file.seek(SeekFrom::Start(at + header)).ok()?;
            let mut data = Vec::new();
            file.take(body).read_to_end(&mut data).ok()?;
            return Some(data);
        }
        at = at.checked_add(size)?;
    }
    None
}

/// The name in a `hdlr` box of a sound track; None for any other track.
fn sound_name(hdlr: &[u8]) -> Option<String> {
    // version and flags, a reserved field, the kind, three reserved fields, the name
    if hdlr.get(8..12)? != b"soun" {
        return None;
    }
    let mut name = hdlr.get(24..)?;
    // QuickTime: a length and the text; MP4: the text and a NUL
    if name.first().is_some_and(|&n| n as usize == name.len() - 1 && !name.ends_with(&[0])) {
        name = &name[1..];
    }
    let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
    Some(String::from_utf8_lossy(&name[..end]).into_owned())
}

/// The names of the sound tracks in file order ("" = no name); empty when the file is not an MP4.
pub fn sound_track_names(path: &Path) -> Vec<String> {
    let Some(moov) = File::open(path).ok().and_then(|mut f| moov(&mut f)) else { return Vec::new() };
    boxes(&moov)
        .filter(|(kind, _)| kind == b"trak")
        .filter_map(|(_, trak)| sound_name(child(child(trak, b"mdia")?, b"hdlr")?))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn make(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [&(body.len() as u32 + 8).to_be_bytes(), kind.as_slice(), body].concat()
    }
    fn track(kind: &[u8; 4], name: &[u8]) -> Vec<u8> {
        let hdlr = make(b"hdlr", &[&[0; 8], kind.as_slice(), &[0; 12], name].concat());
        make(b"trak", &[make(b"tkhd", &[0; 84]), make(b"mdia", &[make(b"mdhd", &[0; 24]), hdlr].concat())].concat())
    }
    fn names(data: &[u8]) -> Vec<String> {
        let path =
            std::env::temp_dir().join(format!("lag-mp4-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::write(&path, data).unwrap();
        let names = sound_track_names(&path);
        std::fs::remove_file(&path).unwrap();
        names
    }
    #[test]
    fn names_come_in_order_wherever_the_table_is() {
        let moov = make(
            b"moov",
            &[
                track(b"vide", b"Video\0"),
                track(b"soun", b"Mix\0"),
                track(b"soun", "Звук гри\0".as_bytes()),
                track(b"soun", b"\0"),
                track(b"soun", b"\x07Discord"),
            ]
            .concat(),
        );
        let ftyp = make(b"ftyp", b"isom");
        // a media box with a 64-bit length, as in clips over 4 GB
        let media = [&1u32.to_be_bytes(), b"mdat".as_slice(), &1016u64.to_be_bytes(), &[7; 1000]].concat();
        let want = ["Mix", "Звук гри", "", "Discord"];
        assert_eq!(names(&[ftyp.clone(), media.clone(), moov.clone()].concat()), want);
        assert_eq!(names(&[ftyp.clone(), moov.clone(), media].concat()), want);
        // a table that runs to the end of the file, and one that is cut off
        let mut open = moov.clone();
        open[..4].fill(0);
        assert_eq!(names(&[ftyp.clone(), open].concat()), want);
        for cut in 0..moov.len() {
            names(&moov[..cut]);
        }
        assert!(names(&ftyp).is_empty() && names(b"").is_empty() && names(&[0xff; 64]).is_empty());
    }
}
