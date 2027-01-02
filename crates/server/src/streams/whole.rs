//! Makes an ordinary MP4 of a recording. MediaMTX writes one in pieces of a second, each with its own index, so
//! that nothing is lost if it stops. A player would have to go through all of them to find a place in it.
//!
//! This reads those indexes, adds one for the whole file at its end, and makes everything before that one box of
//! sound and pictures. Nothing is moved or copied, so hours take a moment.
use std::io::{Error, ErrorKind, Read, Result, Seek, SeekFrom, Write};

/// The largest index of a piece or a file that is read into memory.
const MOST_INDEX: u64 = 16 * 1024 * 1024;
/// Of all tracks together. Twelve hours of 60 pictures a second with sound are half of it.
const MOST_SAMPLES: usize = 10_000_000;

fn damaged(what: &str) -> Error {
    Error::new(ErrorKind::InvalidData, format!("the recording is damaged: {what}"))
}

/// Reads numbers from a box's bytes. Beyond the end there is only an error.
struct From<'a>(&'a [u8]);

impl<'a> From<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let (now, then) = self.0.split_at_checked(count).ok_or_else(|| damaged("a box is too short"))?;
        self.0 = then;
        Ok(now)
    }

    fn u32(&mut self) -> Result<u32> {
        self.take(4).map(|bytes| u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from(self.u32()?) << 32 | u64::from(self.u32()?))
    }

    /// A number whose length goes by the box's version.
    fn long(&mut self, version: u8) -> Result<u64> {
        if version == 1 { self.u64() } else { self.u32().map(u64::from) }
    }

    /// The version and flags most boxes start with.
    fn version(&mut self) -> Result<(u8, u32)> {
        self.u32().map(|word| ((word >> 24) as u8, word & 0xff_ffff))
    }
}

/// The boxes inside a box: their kind and what is in them.
fn boxes(mut inside: &[u8]) -> Result<Vec<([u8; 4], &[u8])>> {
    let mut found = Vec::new();
    while !inside.is_empty() {
        let mut read = From(inside);
        let (length, kind) = (read.u32()? as usize, read.take(4)?);
        if length < 8 || length > inside.len() {
            return Err(damaged("a box is longer than what it is in"));
        }
        found.push(([kind[0], kind[1], kind[2], kind[3]], &inside[8..length]));
        inside = &inside[length..];
    }
    Ok(found)
}

fn find<'a>(inside: &'a [u8], kind: &[u8; 4]) -> Result<&'a [u8]> {
    boxes(inside)?.into_iter().find(|(there, _)| there == kind).map(|(_, inside)| inside).ok_or_else(|| damaged("a box is missing"))
}

fn put(kind: &[u8; 4], inside: &[u8]) -> Vec<u8> {
    [&(inside.len() as u32 + 8).to_be_bytes()[..], kind, inside].concat()
}

/// A box that is a list: its version and flags, how many there are, and those.
fn list(kind: &[u8; 4], version: u8, count: usize, items: &[u8]) -> Vec<u8> {
    put(kind, &[&[version, 0, 0, 0][..], &(count as u32).to_be_bytes(), items].concat())
}

/// How often a value comes in a row, for lists that say it that way.
#[derive(Default)]
struct Runs(Vec<(u32, u32)>);

impl Runs {
    fn push(&mut self, value: u32) {
        match self.0.last_mut() {
            Some((count, last)) if *last == value => *count += 1,
            _ => self.0.push((1, value)),
        }
    }

    /// The last one lasts longer or shorter than was said.
    fn stretch(&mut self, by: i64) {
        if let Some((count, last)) = self.0.pop() {
            if count > 1 {
                self.0.push((count - 1, last));
            }
            self.push(i64::from(last).saturating_add(by).clamp(0, i64::from(u32::MAX)) as u32);
        }
    }

    fn bytes(&self) -> Vec<u8> {
        self.0.iter().flat_map(|(count, value)| [count.to_be_bytes(), value.to_be_bytes()].concat()).collect()
    }
}

struct Track<'a> {
    id: u32,
    /// Its box in the recording, whose descriptions stay as they are.
    trak: &'a [u8],
    /// Steps of its clock in a second.
    clock: u32,
    /// For samples that say nothing themselves: how long, how large and what kind.
    usual: [u32; 3],
    /// When its first sample is, and when the next one would be.
    start: Option<u64>,
    next: u64,
    lengths: Runs,
    /// How much later than its turn a picture is shown.
    delays: Runs,
    sizes: Vec<u8>,
    count: u32,
    /// Pictures that need no other: places to jump to.
    whole: Vec<u8>,
    /// Where each piece of it begins, and how many samples there are in each.
    chunks: Vec<u8>,
    in_chunks: Vec<u32>,
}

impl<'a> Track<'a> {
    fn read(trak: &'a [u8], usual: &[(u32, [u32; 3])]) -> Result<Self> {
        let mut head = From(find(trak, b"tkhd")?);
        let (version, _) = head.version()?;
        head.take(if version == 1 { 16 } else { 8 })?;
        let id = head.u32()?;
        let mut media = From(find(find(trak, b"mdia")?, b"mdhd")?);
        let (version, _) = media.version()?;
        media.take(if version == 1 { 16 } else { 8 })?;
        let clock = media.u32()?.max(1);
        let usual = usual.iter().find(|(track, _)| *track == id).map_or([0; 3], |(_, usual)| *usual);
        Ok(Self { id, trak, clock, usual, start: None, next: 0, lengths: Runs::default(), delays: Runs::default(), sizes: Vec::new(), count: 0, whole: Vec::new(), chunks: Vec::new(), in_chunks: Vec::new() })
    }

    /// Takes in one piece's part about this track. `moof` is where the piece is in the file.
    fn piece(&mut self, traf: &[u8], moof: u64, end: u64) -> Result<()> {
        let mut head = From(find(traf, b"tfhd")?);
        let (_, flags) = head.version()?;
        head.u32()?;
        let base = if flags & 0x1 != 0 { head.u64()? } else { moof };
        if flags & 0x2 != 0 {
            head.u32()?;
        }
        let mut usual = self.usual;
        for (flag, usual) in [0x8, 0x10, 0x20].into_iter().zip(&mut usual) {
            if flags & flag != 0 {
                *usual = head.u32()?;
            }
        }
        let mut time = From(find(traf, b"tfdt")?);
        let (version, _) = time.version()?;
        let at = time.long(version)?;
        if self.start.is_none() {
            (self.start, self.next) = (Some(at), at);
        }
        // Something was lost or came out of turn: the sample before fills it, so that sound and picture stay together.
        self.lengths.stretch((at as i64).wrapping_sub(self.next as i64));
        self.next = at;
        let mut from = base;
        for (_, trun) in boxes(traf)?.into_iter().filter(|(kind, _)| kind == b"trun") {
            let mut run = From(trun);
            let (_, flags) = run.version()?;
            let count = run.u32()?;
            if flags & 0x1 != 0 {
                from = base.checked_add_signed(i64::from(run.u32()? as i32)).ok_or_else(|| damaged("samples before the file"))?;
            }
            let first = if flags & 0x4 != 0 { Some(run.u32()?) } else { None };
            if count == 0 {
                continue;
            }
            // Before any is read: a number alone takes no room in the file.
            if self.count as usize + count as usize > MOST_SAMPLES {
                return Err(damaged("there is too much in it"));
            }
            self.chunks.extend(from.to_be_bytes());
            self.in_chunks.push(count);
            for number in 0..count {
                let mut said = |flag: u32, usual: u32| if flags & flag != 0 { run.u32() } else { Ok(usual) };
                let (length, size) = (said(0x100, usual[0])?, said(0x200, usual[1])?);
                let kind = said(0x400, usual[2])?;
                let delay = said(0x800, 0)?;
                let kind = first.filter(|_| number == 0).unwrap_or(kind);
                self.count += 1;
                self.lengths.push(length);
                self.delays.push(delay);
                self.sizes.extend(size.to_be_bytes());
                if kind & 0x1_0000 == 0 {
                    self.whole.extend(self.count.to_be_bytes());
                }
                self.next = self.next.saturating_add(u64::from(length));
                from = from.saturating_add(u64::from(size));
            }
            if from > end {
                return Err(damaged("samples after the end"));
            }
        }
        Ok(())
    }

    /// How much later the first picture is shown than its turn is. Not below 0.
    fn delay(&self) -> u32 {
        // Only among the first few can the earliest one be.
        self.delays.0.iter().take(32).map(|(_, delay)| *delay as i32).min().unwrap_or(0).max(0) as u32
    }

    /// When something of it is first shown, in seconds.
    fn shown(&self) -> f64 {
        self.start.unwrap_or(0).saturating_add(self.delay().into()) as f64 / f64::from(self.clock)
    }

    fn seconds(&self) -> f64 {
        self.next.saturating_sub(self.start.unwrap_or(0).saturating_add(self.delay().into())) as f64 / f64::from(self.clock)
    }

    /// Its box for the whole file. `clock` is the film's, and `begin` when that begins.
    fn write(&self, clock: u32, begin: f64) -> Result<Vec<u8>> {
        let steps = |seconds: f64| (seconds * f64::from(clock)).round() as u32;
        let (wait, length) = (steps(self.shown() - begin), steps(self.seconds()));
        let mut head = find(self.trak, b"tkhd")?.to_vec();
        let place = if head[0] == 1 { 28..36 } else { 20..24 };
        let whole = (u64::from(wait) + u64::from(length)).to_be_bytes();
        let room = place.len();
        head.get_mut(place).ok_or_else(|| damaged("a track's head"))?.copy_from_slice(&whole[8 - room..]);
        let mut trak = put(b"tkhd", &head);
        if wait > 0 || self.delay() > 0 {
            let edit = |length: u32, from: u32| [length, from, 0x1_0000].into_iter().flat_map(u32::to_be_bytes).collect::<Vec<u8>>();
            let edits = if wait > 0 { [edit(wait, u32::MAX), edit(length, self.delay())].concat() } else { edit(length, self.delay()) };
            trak.extend(put(b"edts", &list(b"elst", 0, edits.len() / 12, &edits)));
        }
        let mut mdia = Vec::new();
        for (kind, inside) in boxes(find(self.trak, b"mdia")?)? {
            mdia.extend(match &kind {
                b"mdhd" => {
                    // The long form: at 90,000 steps a second the short one is full after 13 hours.
                    let language = inside.len().checked_sub(4).map(|at| &inside[at..]).ok_or_else(|| damaged("a track's clock"))?;
                    let length = self.next.saturating_sub(self.start.unwrap_or(0));
                    put(&kind, &[&[1, 0, 0, 0][..], &[0; 16], &self.clock.to_be_bytes(), &length.to_be_bytes(), language].concat())
                }
                b"minf" => {
                    let mut minf = Vec::new();
                    for (kind, inside) in boxes(inside)? {
                        minf.extend(if &kind == b"stbl" { put(&kind, &self.tables(find(inside, b"stsd")?)) } else { put(&kind, inside) });
                    }
                    put(&kind, &minf)
                }
                _ => put(&kind, inside),
            });
        }
        trak.extend(put(b"mdia", &mdia));
        Ok(put(b"trak", &trak))
    }

    fn tables(&self, described: &[u8]) -> Vec<u8> {
        let mut out = put(b"stsd", described);
        out.extend(list(b"stts", 0, self.lengths.0.len(), &self.lengths.bytes()));
        if self.delays.0.iter().any(|(_, delay)| *delay != 0) {
            let negative = self.delays.0.iter().any(|(_, delay)| *delay as i32 <= -1);
            out.extend(list(b"ctts", u8::from(negative), self.delays.0.len(), &self.delays.bytes()));
        }
        if self.whole.len() != self.sizes.len() {
            out.extend(list(b"stss", 0, self.whole.len() / 4, &self.whole));
        }
        let (mut last, mut runs) = (0, Vec::new());
        for (number, count) in self.in_chunks.iter().enumerate().filter(|(_, count)| std::mem::replace(&mut last, **count) != **count) {
            runs.extend([number as u32 + 1, *count, 1].into_iter().flat_map(u32::to_be_bytes));
        }
        out.extend(list(b"stsc", 0, runs.len() / 12, &runs));
        // No size for all, then one for each.
        out.extend(put(b"stsz", &[&[0; 8][..], &self.count.to_be_bytes(), &self.sizes].concat()));
        out.extend(list(b"co64", 0, self.chunks.len() / 8, &self.chunks));
        out
    }
}

/// What is at a place in the file: its kind, and where its inside begins and ends.
fn at(file: &mut (impl Read + Seek), place: u64, end: u64) -> Result<Option<([u8; 4], u64, u64)>> {
    if place + 16 > end {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(place))?;
    let mut head = [0; 16];
    file.read_exact(&mut head)?;
    let mut read = From(&head);
    let (short, kind) = (read.u32()?, [head[4], head[5], head[6], head[7]]);
    read.take(4)?;
    let (start, length) = if short == 1 { (place + 16, read.u64()?) } else { (place + 8, u64::from(short)) };
    let next = place.saturating_add(length);
    Ok((next >= start && next <= end).then_some((kind, start, next)))
}

fn inside(file: &mut (impl Read + Seek), start: u64, next: u64) -> Result<Vec<u8>> {
    if next - start > MOST_INDEX {
        return Err(damaged("an index is too long"));
    }
    let mut bytes = vec![0; (next - start) as usize];
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Finishes a recording, and says how long it is in seconds. Doing it again changes nothing, also after it was
/// broken off. What was still being written when a recording broke off is left out.
pub fn finish(file: &mut std::fs::File) -> Result<f64> {
    let end = file.seek(SeekFrom::End(0))?;
    let Some((b"ftyp", _, first)) = at(file, 0, end)?.as_ref().map(|(kind, start, next)| (kind, start, *next)) else { return Err(damaged("it isn't an MP4")) };
    let Some((kind, start, mut place)) = at(file, first, end)? else { return Err(damaged("it ends after its first box")) };
    if &kind == b"mdat" {
        // It is finished. How long it is stands in the index at its end.
        let Some((_, start, next)) = at(file, place, end)?.filter(|(kind, ..)| kind == b"moov") else { return Err(damaged("its index is missing")) };
        file.seek(SeekFrom::Start(start))?;
        // The film's head is the first in there.
        let mut head = vec![0; (next - start).min(64) as usize];
        file.read_exact(&mut head)?;
        let mut read = From(&head);
        read.take(8)?;
        let (version, _) = read.version()?;
        read.take(if version == 1 { 16 } else { 8 })?;
        let clock = read.u32()?.max(1);
        return Ok(read.long(version)? as f64 / f64::from(clock));
    }
    if &kind != b"moov" {
        return Err(damaged("it doesn't begin with its index"));
    }
    let moov = inside(file, start, place)?;
    let mut usual = Vec::new();
    for (_, trex) in boxes(find(&moov, b"mvex")?)?.into_iter().filter(|(kind, _)| kind == b"trex") {
        let mut read = From(trex);
        read.version()?;
        let track = read.u32()?;
        read.u32()?;
        usual.push((track, [read.u32()?, read.u32()?, read.u32()?]));
    }
    let mut tracks = boxes(&moov)?.into_iter().filter(|(kind, _)| kind == b"trak").map(|(_, trak)| Track::read(trak, &usual)).collect::<Result<Vec<_>>>()?;

    // Everything up to here is whole.
    let mut good = place;
    while let Some((kind, start, next)) = at(file, place, end)? {
        if &kind == b"moof" {
            // Its samples come right after it.
            let Some((b"mdat", _, after)) = at(file, next, end)?.as_ref().map(|(kind, start, next)| (kind, start, *next)) else { break };
            let moof = inside(file, start, next)?;
            for (_, traf) in boxes(&moof)?.into_iter().filter(|(kind, _)| kind == b"traf") {
                let id = From(find(traf, b"tfhd")?.get(4..).unwrap_or_default()).u32()?;
                tracks.iter_mut().find(|track| track.id == id).ok_or_else(|| damaged("samples of no track"))?.piece(traf, place, after)?;
            }
            if tracks.iter().map(|track| track.count as usize).sum::<usize>() > MOST_SAMPLES {
                return Err(damaged("there is too much in it"));
            }
            (place, good) = (after, after);
        } else {
            // The index of a try that was broken off, or something that needn't be kept.
            break;
        }
    }
    tracks.retain(|track| track.count > 0);
    let begin = tracks.iter().map(Track::shown).fold(f64::INFINITY, f64::min);
    let seconds = tracks.iter().map(|track| track.shown() - begin + track.seconds()).fold(0.0, f64::max);
    if tracks.is_empty() {
        return Err(damaged("there is nothing in it"));
    }

    let mut film = find(&moov, b"mvhd")?.to_vec();
    let long = film[0] == 1;
    let (clock_at, room) = if long { (20, 8) } else { (12, 4) };
    let clock = From(film.get(clock_at..).unwrap_or_default()).u32()?.max(1);
    let length = ((seconds * f64::from(clock)).round() as u64).to_be_bytes();
    film.get_mut(clock_at + 4..clock_at + 4 + room).ok_or_else(|| damaged("the film's head"))?.copy_from_slice(&length[8 - room..]);
    let mut index = put(b"mvhd", &film);
    for track in &tracks {
        index.extend(track.write(clock, begin)?);
    }
    // First the new index, and only once that is there for certain, the old one goes.
    file.set_len(good)?;
    file.seek(SeekFrom::Start(good))?;
    file.write_all(&put(b"moov", &index))?;
    file.sync_all()?;
    file.seek(SeekFrom::Start(first))?;
    file.write_all(&[&1_u32.to_be_bytes()[..], b"mdat", &(good - first).to_be_bytes()].concat())?;
    file.sync_all()?;
    Ok(seconds)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Five seconds of a real MediaMTX: a small H.264 picture whose frames depend on later ones, and sound.
    const RECORDED: &[u8] = include_bytes!("../../tests/data/recording.mp4");

    fn finished(bytes: &[u8]) -> (Result<f64>, Vec<u8>) {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(bytes).unwrap();
        let done = finish(&mut file);
        let mut out = Vec::new();
        file.seek(SeekFrom::Start(0)).unwrap();
        file.read_to_end(&mut out).unwrap();
        (done, out)
    }

    /// The boxes of a whole file, where each begins too.
    fn top(bytes: &[u8]) -> Vec<(String, u64)> {
        let (mut file, mut place, mut found) = (std::io::Cursor::new(bytes), 0, Vec::new());
        while let Some((kind, _, next)) = at(&mut file, place, bytes.len() as u64).unwrap() {
            found.push((String::from_utf8(kind.to_vec()).unwrap(), place));
            place = next;
        }
        found
    }

    /// Every sample of a track: where it is, how large, when its turn is and how much later it is shown.
    fn samples(bytes: &[u8], track: usize) -> Vec<(u64, u32, u64, u32)> {
        let (_, start) = top(bytes).pop().unwrap();
        let moov = &bytes[start as usize + 8..];
        let trak = boxes(moov).unwrap().into_iter().filter(|(kind, _)| kind == b"trak").nth(track).unwrap().1;
        let table = find(find(find(trak, b"mdia").unwrap(), b"minf").unwrap(), b"stbl").unwrap();
        let numbers = |kind: &[u8; 4], skip: usize| -> Vec<u32> {
            find(table, kind).map(|inside| inside[skip..].chunks(4).map(|word| u32::from_be_bytes(word.try_into().unwrap())).collect()).unwrap_or_default()
        };
        let spread = |kind| numbers(kind, 8).chunks(2).flat_map(|run| std::iter::repeat_n(run[1], run[0] as usize)).collect::<Vec<u32>>();
        let (sizes, lengths, delays) = (numbers(b"stsz", 12), spread(b"stts"), spread(b"ctts"));
        let (offsets, runs) = (numbers(b"co64", 8), numbers(b"stsc", 8));
        let (mut out, mut time, mut number) = (Vec::new(), 0, 0);
        for (chunk, offset) in offsets.chunks(2).enumerate() {
            let count = runs.chunks(3).take_while(|run| run[0] as usize <= chunk + 1).last().unwrap()[1];
            let mut from = u64::from(offset[0]) << 32 | u64::from(offset[1]);
            for _ in 0..count {
                out.push((from, sizes[number], time, delays.get(number).copied().unwrap_or(0)));
                (from, time, number) = (from + u64::from(sizes[number]), time + u64::from(lengths[number]), number + 1);
            }
        }
        assert_eq!((number, number), (sizes.len(), lengths.len()));
        out
    }

    #[test]
    fn a_recording_becomes_one_whole_file() {
        let (seconds, out) = finished(RECORDED);
        assert!((seconds.unwrap() - 4.992).abs() < 0.001);
        assert_eq!(top(&out).iter().map(|(kind, _)| kind.as_str()).collect::<Vec<_>>(), ["ftyp", "mdat", "moov"]);
        // As many as ffprobe counts, and each is where the recording had it.
        let (pictures, sound) = (samples(&out, 0), samples(&out, 1));
        assert_eq!((pictures.len(), sound.len()), (74, 234));
        assert!(pictures.iter().any(|(.., delay)| *delay > 0), "some are shown later than their turn");
        for (from, size, ..) in &pictures {
            // H.264 in MP4 says how long each piece is. The first of them is where it should be.
            let length = u32::from_be_bytes(out[*from as usize..][..4].try_into().unwrap());
            assert!(length > 0 && length + 4 <= *size, "{length} in {size}");
        }
        assert_eq!(out[16 + top(&out)[1].1 as usize..top(&out)[2].1 as usize], RECORDED[16 + top(&out)[1].1 as usize..], "nothing in between is touched");
    }

    #[test]
    fn doing_it_again_changes_nothing() {
        let (first, once) = finished(RECORDED);
        let (second, twice) = finished(&once);
        assert!((first.unwrap() - second.unwrap()).abs() < 0.001);
        assert!(once == twice);
        // Broken off once the new index was there, wholly or in part, and the old one still was too.
        let begin = top(RECORDED)[1].1 as usize;
        let mut half = once.clone();
        half[begin..begin + 16].copy_from_slice(&RECORDED[begin..begin + 16]);
        assert!(finished(&half).1 == once);
        assert!(finished(&half[..half.len() - 100]).1 == once);
    }

    #[test]
    fn what_was_cut_off_keeps_what_it_has() {
        let pieces: Vec<u64> = top(RECORDED).into_iter().filter(|(kind, _)| kind == "moof").map(|(_, at)| at).collect();
        assert!(pieces.len() >= 4);
        let (seconds, out) = finished(&RECORDED[..pieces[3] as usize + 200]);
        let seconds = seconds.unwrap();
        assert!((2.0..4.5).contains(&seconds), "{seconds}");
        assert_eq!(top(&out)[2], ("moov".into(), pieces[3]));
        // Every place it can be cut at gives a file or says that there is nothing, and never more than that.
        for end in (0..RECORDED.len()).step_by(97) {
            let (done, out) = finished(&RECORDED[..end]);
            match done {
                Ok(_) => assert_eq!(top(&out).len(), 3, "{end}"),
                Err(error) => assert_eq!(error.kind(), ErrorKind::InvalidData, "{end}: {error}"),
            }
        }
    }

    #[test]
    fn a_damaged_one_is_refused() {
        for nothing in [&b""[..], b"not a film at all, but long enough", &[0; 64], &[255; 64]] {
            assert_eq!(finished(nothing).0.unwrap_err().kind(), ErrorKind::InvalidData);
        }
        // Whatever is wrong in an index, it doesn't bring the server down.
        let end = top(RECORDED)[3].1 as usize;
        for place in 0..end {
            for value in [0, 1, 127, 255] {
                let mut bytes = RECORDED[..12_000].to_vec();
                bytes[place] = value;
                let _ = finished(&bytes);
            }
        }
    }
}
