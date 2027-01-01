//! The directories of a TIFF structure, which is what EXIF metadata is.
//!
//! Most formats store EXIF as one block that the codecs pass along without looking inside. A format whose
//! container is itself a TIFF structure (JPEG XR) keeps the EXIF and GPS directories among its own, at
//! offsets that only mean something in that file: such a codec takes the directories out of the block and
//! puts them back with this module.

/// The tag of the pointer to the EXIF directory.
pub const EXIF_DIRECTORY: u16 = 0x8769;

/// The tag of the pointer to the GPS directory.
pub const GPS_DIRECTORY: u16 = 0x8825;

/// The tag of the pointer to the interoperability directory, in the EXIF directory.
pub const INTEROPERABILITY_DIRECTORY: u16 = 0xA005;

/// The type of an entry that holds 32-bit unsigned numbers, which is what a pointer to a directory is.
const LONG: u16 = 4;

/// How deep directories are followed.
const MAX_DEPTH: u32 = 4;

/// The most bytes the values of one structure may take.
const MAX_BYTES: usize = 64 << 20;

/// The value of an entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Value {
    /// The elements of the value, in little-endian order.
    Data(Vec<u8>),
    /// The directory the entry points to.
    Directory(Directory),
}

/// An entry of a directory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    /// The tag.
    pub tag: u16,
    /// The type of the elements (1 = BYTE, 2 = ASCII, 3 = SHORT, 4 = LONG, 5 = RATIONAL, ...).
    pub kind: u16,
    /// The number of elements.
    pub count: u32,
    /// The elements, or the directory a pointer leads to.
    pub value: Value,
}

/// A directory with the directories it points to.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Directory {
    /// The entries, in the order of their tags.
    pub entries: Vec<Entry>,
}

/// Returns the size of an element of a type, and the size of the units it is made of.
const fn element(kind: u16) -> Option<(usize, usize)> {
    match kind {
        1 | 2 | 6 | 7 => Some((1, 1)),
        3 | 8 => Some((2, 2)),
        4 | 9 | 11 | 13 => Some((4, 4)),
        // Rationals are two 32-bit numbers
        5 | 10 => Some((8, 4)),
        12 => Some((8, 8)),
        _ => None,
    }
}

impl Directory {
    /// Reads the directory at an offset of a structure, and the directories it points to. `fetch` returns
    /// the bytes at an offset of the structure, or nothing when it has no such bytes.
    ///
    /// Entries that cannot be read (an unknown type, a value outside the structure) are left out; a
    /// directory that cannot be read at all gives `None`.
    pub fn read(
        fetch: &mut dyn FnMut(u64, usize) -> Option<Vec<u8>>,
        offset: u64,
        big_endian: bool,
    ) -> Option<Self> {
        let mut budget = MAX_BYTES;
        Self::read_at(fetch, offset, big_endian, 0, &mut budget)
    }

    fn read_at(
        fetch: &mut dyn FnMut(u64, usize) -> Option<Vec<u8>>,
        offset: u64,
        big_endian: bool,
        depth: u32,
        budget: &mut usize,
    ) -> Option<Self> {
        if depth >= MAX_DEPTH {
            return None;
        }
        let short = |bytes: &[u8]| {
            let pair = [bytes[0], bytes[1]];
            if big_endian { u16::from_be_bytes(pair) } else { u16::from_le_bytes(pair) }
        };
        let long = |bytes: &[u8]| {
            let four = [bytes[0], bytes[1], bytes[2], bytes[3]];
            if big_endian { u32::from_be_bytes(four) } else { u32::from_le_bytes(four) }
        };
        let count = usize::from(short(&fetch(offset, 2).filter(|head| head.len() == 2)?));
        let table = fetch(offset.checked_add(2)?, count * 12).filter(|table| table.len() == count * 12)?;
        *budget = budget.checked_sub(table.len())?;
        let mut entries = Vec::with_capacity(count);
        for raw in table.chunks_exact(12) {
            let (tag, kind, count) = (short(raw), short(&raw[2..]), long(&raw[4..]));
            let pointer = matches!(tag, EXIF_DIRECTORY | GPS_DIRECTORY | INTEROPERABILITY_DIRECTORY);
            if pointer && matches!(kind, 4 | 13) && count == 1 {
                let target = u64::from(long(&raw[8..]));
                if let Some(directory) = Self::read_at(fetch, target, big_endian, depth + 1, budget) {
                    entries.push(Entry { tag, kind: LONG, count: 1, value: Value::Directory(directory) });
                }
                continue;
            }
            let Some((size, unit)) = element(kind) else { continue };
            let Some(length) = size.checked_mul(count as usize).filter(|length| *length <= *budget) else {
                continue;
            };
            let mut data = if length <= 4 {
                raw[8..8 + length].to_vec()
            } else {
                match fetch(u64::from(long(&raw[8..])), length) {
                    Some(data) if data.len() == length => data,
                    _ => continue,
                }
            };
            *budget -= length;
            if big_endian && unit > 1 {
                data.chunks_exact_mut(unit).for_each(<[u8]>::reverse);
            }
            entries.push(Entry { tag, kind, count, value: Value::Data(data) });
        }
        Some(Self { entries })
    }

    /// Reads the first directory of a TIFF structure that is held in memory, as EXIF blocks are.
    #[must_use]
    pub fn from_tiff(tiff: &[u8]) -> Option<Self> {
        let big_endian = match tiff.get(..4)? {
            [b'I', b'I', 42, 0] => false,
            [b'M', b'M', 0, 42] => true,
            _ => return None,
        };
        let four: [u8; 4] = tiff.get(4..8)?.try_into().ok()?;
        let first = if big_endian { u32::from_be_bytes(four) } else { u32::from_le_bytes(four) };
        let mut fetch = |offset: u64, length: usize| {
            let start = usize::try_from(offset).ok()?;
            tiff.get(start..start.checked_add(length)?).map(<[u8]>::to_vec)
        };
        Self::read(&mut fetch, u64::from(first), big_endian)
    }

    /// Writes the directory as a little-endian TIFF structure.
    #[must_use]
    pub fn to_tiff(&self) -> Vec<u8> {
        let mut tiff = b"II*\0\x08\0\0\0".to_vec();
        self.append(&mut tiff, 0);
        tiff
    }

    /// Writes the directory, little-endian, as it is when it starts at offset `base` of a structure: first
    /// the entries, then the values that do not fit in them, then the directories it points to.
    #[must_use]
    pub fn serialize(&self, base: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        self.append(&mut bytes, base);
        bytes
    }

    /// Appends the directory to a structure that starts `base` bytes before `out` does.
    fn append(&self, out: &mut Vec<u8>, base: u32) {
        let entries = &self.entries[..self.entries.len().min(usize::from(u16::MAX))];
        let start = out.len();
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.resize(start + 2 + entries.len() * 12 + 4, 0);
        let position = |out: &Vec<u8>| base.wrapping_add(out.len() as u32);
        let mut directories = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            let at = start + 2 + index * 12;
            out[at..at + 2].copy_from_slice(&entry.tag.to_le_bytes());
            out[at + 2..at + 4].copy_from_slice(&entry.kind.to_le_bytes());
            out[at + 4..at + 8].copy_from_slice(&entry.count.to_le_bytes());
            match &entry.value {
                Value::Data(data) if data.len() <= 4 => {
                    out[at + 8..at + 8 + data.len()].copy_from_slice(data)
                }
                Value::Data(data) => {
                    // Values start at even offsets
                    if position(out) % 2 == 1 {
                        out.push(0);
                    }
                    let offset = position(out);
                    out[at + 8..at + 12].copy_from_slice(&offset.to_le_bytes());
                    out.extend_from_slice(data);
                }
                Value::Directory(directory) => directories.push((at, directory)),
            }
        }
        for (at, directory) in directories {
            if position(out) % 2 == 1 {
                out.push(0);
            }
            let offset = position(out);
            out[at + 8..at + 12].copy_from_slice(&offset.to_le_bytes());
            directory.append(out, base);
        }
    }

    /// Returns the entry with a tag.
    #[must_use]
    pub fn entry(&self, tag: u16) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.tag == tag)
    }

    /// Returns the directory the entry with a tag points to.
    #[must_use]
    pub fn directory(&self, tag: u16) -> Option<&Directory> {
        match &self.entry(tag)?.value {
            Value::Directory(directory) => Some(directory),
            Value::Data(_) => None,
        }
    }

    /// Removes the entry with a tag, and returns it.
    pub fn remove(&mut self, tag: u16) -> Option<Entry> {
        let index = self.entries.iter().position(|entry| entry.tag == tag)?;
        Some(self.entries.remove(index))
    }

    /// Puts an entry where its tag belongs, in place of the one with the same tag when there is one.
    pub fn set(&mut self, entry: Entry) {
        self.remove(entry.tag);
        let index = self.entries.partition_point(|other| other.tag < entry.tag);
        self.entries.insert(index, entry);
    }

    /// Makes the entry with a tag point to a directory.
    pub fn set_directory(&mut self, tag: u16, directory: Directory) {
        self.set(Entry { tag, kind: LONG, count: 1, value: Value::Directory(directory) });
    }
}

/// The tag of the orientation of a picture, and the type of its value.
const ORIENTATION: u16 = 0x0112;
const SHORT: u16 = 3;

/// Finds the orientation of a picture in EXIF data: where its value lies, and whether it is big-endian.
fn orientation_place(exif: &[u8]) -> Option<(usize, bool)> {
    let big_endian = match exif.get(..4)? {
        b"MM\0*" => true,
        b"II*\0" => false,
        _ => return None,
    };
    let short = |bytes: &[u8]| {
        let bytes = [bytes[0], bytes[1]];
        if big_endian { u16::from_be_bytes(bytes) } else { u16::from_le_bytes(bytes) }
    };
    let long = |bytes: &[u8]| {
        let bytes = [bytes[0], bytes[1], bytes[2], bytes[3]];
        if big_endian { u32::from_be_bytes(bytes) } else { u32::from_le_bytes(bytes) }
    };
    let directory = long(exif.get(4..8)?) as usize;
    let count = usize::from(short(exif.get(directory..)?.get(..2)?));
    for index in 0..count {
        let start = directory.checked_add(2 + index * 12)?;
        let entry = exif.get(start..start.checked_add(12)?)?;
        if short(entry) == ORIENTATION && short(&entry[2..]) == SHORT && long(&entry[4..]) == 1 {
            return Some((start + 8, big_endian));
        }
    }
    None
}

/// Returns the orientation EXIF data gives a picture, 1 to 8, when it gives one.
#[must_use]
pub fn orientation(exif: &[u8]) -> Option<u16> {
    let (place, big_endian) = orientation_place(exif)?;
    let bytes = [exif[place], exif[place + 1]];
    let value = if big_endian { u16::from_be_bytes(bytes) } else { u16::from_le_bytes(bytes) };
    (1..=8).contains(&value).then_some(value)
}

/// Makes EXIF data say that the picture is upright, in place.
///
/// The formats built on HEIF keep the orientation of a picture in its rotation and mirror properties, which
/// a decoder applies; the orientation of the EXIF data is to be ignored there, and a reader that applied it
/// as well would turn the picture twice.
pub fn set_upright(exif: &mut [u8]) {
    if let Some((place, big_endian)) = orientation_place(exif) {
        let one = if big_endian { 1u16.to_be_bytes() } else { 1u16.to_le_bytes() };
        exif[place..place + 2].copy_from_slice(&one);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_orientation_is_found_and_reset() {
        let mut little = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec();
        let mut big = b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x08\0\0\0\0\0\0".to_vec();
        assert_eq!((orientation(&little), orientation(&big)), (Some(6), Some(8)));
        set_upright(&mut little);
        set_upright(&mut big);
        assert_eq!((orientation(&little), orientation(&big)), (Some(1), Some(1)));
        for broken in [
            &b""[..],
            b"II*\0",
            b"II*\0\xFF\xFF\xFF\xFF",
            b"II*\0\x08\0\0\0\x09\0\x12\x01",
            b"XX*\0\x08\0\0\0",
        ] {
            assert_eq!(orientation(broken), None);
            set_upright(&mut broken.to_vec());
        }
    }
    fn data(tag: u16, kind: u16, count: u32, bytes: &[u8]) -> Entry {
        Entry { tag, kind, count, value: Value::Data(bytes.to_vec()) }
    }

    fn sample() -> Directory {
        let mut interoperability = Directory::default();
        interoperability.set(data(1, 2, 4, b"R98\0"));
        let mut exif = Directory::default();
        exif.set(data(0x829A, 5, 1, &[1, 0, 0, 0, 250, 0, 0, 0]));
        exif.set(data(0x9003, 2, 20, b"2026:12:31 10:00:00\0"));
        exif.set(data(0x8827, 3, 1, &[100, 0]));
        exif.set_directory(INTEROPERABILITY_DIRECTORY, interoperability);
        let mut gps = Directory::default();
        gps.set(data(2, 5, 3, &[52, 0, 0, 0, 1, 0, 0, 0, 30, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0]));
        let mut first = Directory::default();
        first.set(data(0x010F, 2, 7, b"Camera\0"));
        first.set(data(0x0112, 3, 1, &[6, 0]));
        first.set_directory(GPS_DIRECTORY, gps);
        first.set_directory(EXIF_DIRECTORY, exif);
        first
    }

    #[test]
    fn what_is_written_is_read_back() {
        let directory = sample();
        let tags: Vec<u16> = directory.entries.iter().map(|entry| entry.tag).collect();
        assert_eq!(tags, [0x010F, 0x0112, EXIF_DIRECTORY, GPS_DIRECTORY]);
        let tiff = directory.to_tiff();
        assert_eq!(Directory::from_tiff(&tiff), Some(directory.clone()));
        // A directory on its own, at another place, is the same directory
        let bytes = directory.serialize(1000);
        let mut fetch = |offset: u64, length: usize| {
            let start = usize::try_from(offset.checked_sub(1000)?).ok()?;
            bytes.get(start..start + length).map(<[u8]>::to_vec)
        };
        assert_eq!(Directory::read(&mut fetch, 1000, false), Some(directory));
    }

    #[test]
    fn big_endian_structures_are_read() {
        // One directory: a SHORT of 6 in the entry, and a RATIONAL of 1/250 after it
        let mut tiff = b"MM\0*\0\0\0\x08\0\x02".to_vec();
        tiff.extend_from_slice(&[0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0]);
        tiff.extend_from_slice(&[0x82, 0x9A, 0, 5, 0, 0, 0, 1, 0, 0, 0, 38]);
        tiff.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 250]);
        let directory = Directory::from_tiff(&tiff).unwrap_or_default();
        assert_eq!(directory.entries[0], data(0x0112, 3, 1, &[6, 0]));
        assert_eq!(directory.entries[1], data(0x829A, 5, 1, &[1, 0, 0, 0, 250, 0, 0, 0]));
    }

    #[test]
    fn damaged_structures_do_no_harm() {
        assert_eq!(Directory::from_tiff(b""), None);
        assert_eq!(Directory::from_tiff(b"II*\0"), None);
        assert_eq!(Directory::from_tiff(b"II+\0\x08\0\0\0\0\0"), None);
        assert_eq!(Directory::from_tiff(b"II*\0\xFF\xFF\xFF\xFF"), None);
        // A directory that points to itself ends where the depth does
        let mut tiff = b"II*\0\x08\0\0\0\x01\0".to_vec();
        tiff.extend_from_slice(&[0x69, 0x87, 4, 0, 1, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0]);
        let directory = Directory::from_tiff(&tiff).unwrap_or_default();
        assert!(directory.directory(EXIF_DIRECTORY).is_some());
        // Values that are not there, and types nobody knows, are left out
        let mut tiff = b"II*\0\x08\0\0\0\x03\0".to_vec();
        tiff.extend_from_slice(&[1, 0, 2, 0, 0xFF, 0xFF, 0xFF, 0x7F, 0, 1, 0, 0]);
        tiff.extend_from_slice(&[2, 0, 99, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
        tiff.extend_from_slice(&[3, 0, 1, 0, 2, 0, 0, 0, 7, 9, 0, 0]);
        assert_eq!(Directory::from_tiff(&tiff), Some(Directory { entries: vec![data(3, 1, 2, &[7, 9])] }));
        let cut = &sample().to_tiff()[..60];
        assert!(Directory::from_tiff(cut).is_none_or(|directory| directory.entries.len() < 4));
    }
}
