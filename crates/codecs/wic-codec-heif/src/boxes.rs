//! The boxes of a file that say how many pictures a sequence has and how long each is shown: the library
//! decodes the pictures of a sequence one after the other, and does not say either beforehand.

use std::io::{self, SeekFrom};

use wic_codecs_core::Source;

/// The most boxes looked at inside one box, and the most bytes read of one table.
const MAX_BOXES: usize = 4096;
const MAX_TABLE: u64 = 64 << 20;

/// The times of the pictures of a sequence.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Timing {
    /// The identifier of the track.
    pub(crate) track: u32,
    /// The number of pictures.
    pub(crate) count: u32,
    /// Units of time a second.
    pub(crate) timescale: u32,
    /// Runs of pictures of one duration: the index of the first picture after the run, and the duration.
    runs: Vec<(u64, u32)>,
}

impl Timing {
    /// Returns how long a picture is shown, in milliseconds.
    pub(crate) fn duration_ms(&self, index: u32) -> u32 {
        let run = self.runs.partition_point(|&(end, _)| end <= u64::from(index));
        let units = self.runs.get(run).map_or(0, |&(_, duration)| duration);
        let milliseconds = u64::from(units) * 1000 / u64::from(self.timescale.max(1));
        u32::try_from(milliseconds).unwrap_or(u32::MAX)
    }
}

/// A box: its type and where its content lies.
#[derive(Copy, Clone)]
struct Part {
    kind: [u8; 4],
    start: u64,
    end: u64,
}

/// Lists the boxes between two places of a file.
fn parts(source: &mut dyn Source, mut position: u64, end: u64) -> io::Result<Vec<Part>> {
    let mut list = Vec::new();
    while end.saturating_sub(position) >= 8 && list.len() < MAX_BOXES {
        let mut header = [0u8; 16];
        source.seek(SeekFrom::Start(position))?;
        source.read_exact(&mut header[..8])?;
        let mut size = u64::from(u32::from_be_bytes([header[0], header[1], header[2], header[3]]));
        let mut start = position + 8;
        if size == 1 {
            if end - position < 16 {
                break;
            }
            source.read_exact(&mut header[8..])?;
            size = u64::from_be_bytes([
                header[8], header[9], header[10], header[11], header[12], header[13], header[14], header[15],
            ]);
            start = position + 16;
        } else if size == 0 {
            size = end - position;
        }
        let Some(next) = position.checked_add(size).filter(|next| *next <= end && *next >= start) else {
            break;
        };
        list.push(Part { kind: [header[4], header[5], header[6], header[7]], start, end: next });
        position = next;
    }
    Ok(list)
}

/// Reads the content of a box, or its beginning.
fn content(source: &mut dyn Source, part: Part, most: u64) -> io::Result<Vec<u8>> {
    let length = (part.end - part.start).min(most) as usize;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
    bytes.resize(length, 0);
    source.seek(SeekFrom::Start(part.start))?;
    source.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn long(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn find(list: &[Part], kind: &[u8; 4]) -> Option<Part> {
    list.iter().copied().find(|part| &part.kind == kind)
}

/// Reads the times of the first track of pictures of a file; `None` for a file without one.
pub(crate) fn timing(source: &mut dyn Source, length: u64) -> io::Result<Option<Timing>> {
    let top = parts(source, 0, length)?;
    let Some(movie) = find(&top, b"moov") else { return Ok(None) };
    for track in parts(source, movie.start, movie.end)?.into_iter().filter(|part| &part.kind == b"trak") {
        let inside = parts(source, track.start, track.end)?;
        let (Some(header), Some(media)) = (find(&inside, b"tkhd"), find(&inside, b"mdia")) else { continue };
        let media = parts(source, media.start, media.end)?;
        let (Some(handler), Some(media_header), Some(information)) =
            (find(&media, b"hdlr"), find(&media, b"mdhd"), find(&media, b"minf"))
        else {
            continue;
        };
        // Pictures are in tracks of image sequences and of video
        let handler = content(source, handler, 12)?;
        if !matches!(handler.get(8..12), Some(b"pict" | b"vide")) {
            continue;
        }
        // The fields of the two versions of these boxes differ in the size of the times before them
        let wide = |bytes: &[u8]| if bytes.first() == Some(&1) { 20 } else { 12 };
        let header = content(source, header, 32)?;
        let media_header = content(source, media_header, 32)?;
        let (Some(identifier), Some(timescale)) =
            (long(&header, wide(&header)), long(&media_header, wide(&media_header)))
        else {
            continue;
        };
        let information = parts(source, information.start, information.end)?;
        let Some(table) = find(&information, b"stbl") else { continue };
        let table = parts(source, table.start, table.end)?;
        let count = if let Some(sizes) = find(&table, b"stsz") {
            long(&content(source, sizes, 12)?, 8)
        } else if let Some(sizes) = find(&table, b"stz2") {
            long(&content(source, sizes, 12)?, 8)
        } else {
            None
        };
        let (Some(count), Some(times)) = (count, find(&table, b"stts")) else { continue };
        let times = content(source, times, MAX_TABLE)?;
        let entries = long(&times, 4).unwrap_or(0) as usize;
        let mut runs = Vec::new();
        let mut end = 0u64;
        for entry in times.get(8..).unwrap_or(&[]).chunks_exact(8).take(entries) {
            end += u64::from(u32::from_be_bytes([entry[0], entry[1], entry[2], entry[3]]));
            runs.push((end, u32::from_be_bytes([entry[4], entry[5], entry[6], entry[7]])));
        }
        return Ok(Some(Timing { track: identifier, count, timescale, runs }));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn pack(kind: &[u8; 4], content: &[u8]) -> Vec<u8> {
        [&(content.len() as u32 + 8).to_be_bytes()[..], kind, content].concat()
    }

    #[test]
    fn the_times_of_a_sequence_are_read() {
        let mut header = vec![0u8; 12];
        header.extend(7u32.to_be_bytes());
        let mut media_header = vec![0u8; 12];
        media_header.extend(600u32.to_be_bytes());
        let handler = [&[0u8; 8][..], b"pict", &[0; 12]].concat();
        let times = [
            &[0u8; 4][..],
            &2u32.to_be_bytes(),
            &3u32.to_be_bytes(),
            &60u32.to_be_bytes(),
            &2u32.to_be_bytes(),
            &300u32.to_be_bytes(),
        ]
        .concat();
        let sizes = [&[0u8; 8][..], &5u32.to_be_bytes()].concat();
        let table = pack(b"stbl", &[pack(b"stts", &times), pack(b"stsz", &sizes)].concat());
        let media = pack(
            b"mdia",
            &[pack(b"mdhd", &media_header), pack(b"hdlr", &handler), pack(b"minf", &table)].concat(),
        );
        let sound = pack(b"trak", &pack(b"tkhd", &[0; 20]));
        let track = pack(b"trak", &[pack(b"tkhd", &header), media].concat());
        let file =
            [pack(b"ftyp", b"msf1"), pack(b"moov", &[sound, track].concat()), pack(b"mdat", &[1, 2, 3])]
                .concat();
        let length = file.len() as u64;
        let timing = timing(&mut Cursor::new(file.clone()), length).unwrap().unwrap();
        assert_eq!((timing.track, timing.count, timing.timescale), (7, 5, 600));
        let durations: Vec<u32> = (0..6).map(|index| timing.duration_ms(index)).collect();
        assert_eq!(durations, [100, 100, 100, 500, 500, 0]);
        // Files without a sequence, and files that end early
        assert_eq!(super::timing(&mut Cursor::new(pack(b"ftyp", b"heic")), 12).unwrap(), None);
        for length in 0..file.len() {
            let _ = super::timing(&mut Cursor::new(file[..length].to_vec()), length as u64);
        }
    }
}
