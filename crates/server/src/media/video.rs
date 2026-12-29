//! Videos and sound in MP4 and QuickTime files: what they say about where and with what they were made is
//! written over with nothing. Every part keeps its place and length, so the file plays as before and hasn't to
//! be put together again.
//!
//! What a camera records as a track of its own, such as the GPS of some action cameras, stays.
use std::io::{Read, Result, Seek, SeekFrom, Write};

/// No real file has more parts than this on the levels that are looked at.
const MOST_PARTS: usize = 20_000;

/// Blanks the notes. False for a file with more parts than a real one has.
pub fn clean(file: &mut (impl Read + Write + Seek)) -> Result<bool> {
    let end = file.seek(SeekFrom::End(0))?;
    let mut left = MOST_PARTS;
    // Where to go on looking, innermost last.
    let mut open = vec![(0, end)];
    while let Some((at, end)) = open.pop() {
        if end - at < 8 {
            continue;
        }
        let Some(fewer) = left.checked_sub(1) else { return Ok(false) };
        left = fewer;
        file.seek(SeekFrom::Start(at))?;
        let mut head = [0; 8];
        file.read_exact(&mut head)?;
        let (mut start, kind) = (at + 8, &head[4..]);
        let next = match u32::from_be_bytes([head[0], head[1], head[2], head[3]]) {
            // To the end.
            0 => end,
            1 if end - start >= 8 => {
                let mut long = [0; 8];
                file.read_exact(&mut long)?;
                start += 8;
                at.saturating_add(u64::from_be_bytes(long))
            }
            length => at + u64::from(length),
        };
        // Damaged from here on. Players stop here too.
        if next < start || next > end {
            continue;
        }
        open.push((next, end));
        match kind {
            b"moov" | b"trak" => open.push((start, next)),
            b"udta" | b"meta" | b"uuid" => {
                file.seek(SeekFrom::Start(at + 4))?;
                file.write_all(b"free")?;
                file.seek(SeekFrom::Start(start))?;
                std::io::copy(&mut std::io::repeat(0).take(next - start), file)?;
            }
            _ => {}
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn part(kind: &[u8; 4], inside: &[u8]) -> Vec<u8> {
        [&(inside.len() as u32 + 8).to_be_bytes()[..], kind, inside].concat()
    }

    fn cleaned(file: &[u8]) -> (bool, Vec<u8>) {
        let mut file = Cursor::new(file.to_vec());
        let good = clean(&mut file).expect("memory can be read");
        (good, file.into_inner())
    }

    #[test]
    fn where_it_was_filmed_goes_and_the_rest_stays() {
        let place = part(b"udta", &part(b"\xa9xyz", b"+52.1-SECRET/"));
        let track = part(b"trak", &[part(b"tkhd", b"KEPT-TRACK"), part(b"meta", b"SECRET")].concat());
        let moov = part(b"moov", &[part(b"mvhd", b"KEPT-HEAD"), track, place, part(b"meta", b"com.apple.quicktime.location.ISO6709 SECRET")].concat());
        // The pictures, with a length in the long form.
        let mdat = [&1_u32.to_be_bytes()[..], b"mdat", &31_u64.to_be_bytes(), b"udta KEPT-PIXELS"[..15].as_ref()].concat();
        let file = [part(b"ftyp", b"isom"), mdat, moov, part(b"uuid", b"XMP SECRET")].concat();
        let (good, after) = cleaned(&file);
        let has = |what: &str| after.windows(what.len()).any(|part| part == what.as_bytes());
        assert!(good && !has("SECRET") && !has("52.1"));
        assert!(has("KEPT-TRACK") && has("KEPT-HEAD") && has("udta KEPT-PIXEL"));
        assert_eq!(after.len(), file.len(), "nothing moved");
    }

    #[test]
    fn crafted_files_end_soon() {
        let whole = [part(b"ftyp", b"isom"), part(b"moov", &part(b"udta", b"x"))].concat();
        for length in 0..whole.len() {
            assert!(cleaned(&whole[..length]).0);
        }
        for size in [[0, 0, 0, 1], [0, 0, 0, 2], [0xff; 4]] {
            assert!(cleaned(&[&size[..], b"moov", &[0xff; 8]].concat()).0);
        }
        assert!(!cleaned(&part(b"free", b"").repeat(MOST_PARTS + 1)).0);
    }
}
