//! The boxes of a JP2 file: the ones the encoder writes around the codestream of the library, and the ones
//! the decoder reads for what the library leaves out (resolution, EXIF, XMP).

use std::io::{self, Seek, SeekFrom, Write};

use wic_codecs_core::{Settings, Source};

/// The first bytes of a JP2 file: the signature box.
pub(crate) const SIGNATURE: [u8; 12] = [0, 0, 0, 0x0C, 0x6A, 0x50, 0x20, 0x20, 0x0D, 0x0A, 0x87, 0x0A];

/// The first bytes of a bare codestream: the SOC and SIZ markers.
pub(crate) const CODESTREAM: [u8; 4] = [0xFF, 0x4F, 0xFF, 0x51];

/// The UUID of a box that holds EXIF as a TIFF structure.
const EXIF_UUID: [u8; 16] = *b"JpgTiffExif->JP2";

/// The UUID of a box that holds XMP.
const XMP_UUID: [u8; 16] =
    [0xBE, 0x7A, 0xCF, 0xCB, 0x97, 0xA9, 0x42, 0xE8, 0x9C, 0x71, 0x99, 0x94, 0x91, 0xE3, 0xAF, 0xAC];

/// Meters in an inch.
const INCH: f64 = 0.0254;

/// What the decoder reads from the boxes itself.
#[derive(Default)]
pub(crate) struct Extras {
    pub(crate) exif: Option<Vec<u8>>,
    pub(crate) xmp: Option<Vec<u8>>,
    pub(crate) dpi: Option<(f64, f64)>,
    /// The columns of the palette, and whether one of them has more than 8 bits.
    pub(crate) palette: Option<(usize, bool)>,
}

/// Reads the header of the box at a position: its type and where its contents start and end.
fn box_at(source: &mut dyn Source, position: u64, end: u64) -> Option<([u8; 4], u64, u64)> {
    if position.checked_add(8)? > end {
        return None;
    }
    let mut header = [0u8; 16];
    source.seek(SeekFrom::Start(position)).ok()?;
    source.read_exact(&mut header[..8]).ok()?;
    let kind = [header[4], header[5], header[6], header[7]];
    let (start, length) = match u32::from_be_bytes([header[0], header[1], header[2], header[3]]) {
        // To the end of what holds the box
        0 => (position + 8, end - position),
        1 => {
            source.read_exact(&mut header[8..]).ok()?;
            (position + 16, u64::from_be_bytes(header[8..].try_into().ok()?))
        }
        length => (position + 8, u64::from(length)),
    };
    let stop = position.checked_add(length)?;
    (stop >= start && stop <= end).then_some((kind, start, stop))
}

fn read_bytes(source: &mut dyn Source, start: u64, end: u64) -> Option<Vec<u8>> {
    let length = usize::try_from(end - start).ok()?;
    if length as u64 > Settings::get().memory_limit.min(1 << 30) {
        return None;
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).ok()?;
    bytes.resize(length, 0);
    source.seek(SeekFrom::Start(start)).ok()?;
    source.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

/// Reads a resolution box: pixels per meter, vertical then horizontal, each as a fraction and a power of ten.
fn resolution(source: &mut dyn Source, start: u64, end: u64) -> Option<(f64, f64)> {
    let bytes = read_bytes(source, start, end.min(start + 10))?;
    let field = |index: usize| f64::from(u16::from_be_bytes([bytes[index], bytes[index + 1]]));
    let (&vertical, &horizontal) = (bytes.get(8)?, bytes.get(9)?);
    let dpi = |numerator: f64, denominator: f64, exponent: u8| {
        let dpi = numerator / denominator * 10f64.powi(i32::from(exponent as i8)) * INCH;
        // What is left of rounding the fraction to 16 bits is not part of the number
        (dpi.is_finite() && dpi > 0.0).then(|| (dpi * 10_000.0).round() / 10_000.0)
    };
    Some((dpi(field(4), field(6), horizontal)?, dpi(field(0), field(2), vertical)?))
}

/// Reads what the library leaves out of a JP2 file of `length` bytes. A file whose boxes cannot be followed
/// gives what was found until then.
pub(crate) fn read_extras(source: &mut dyn Source, length: u64) -> Extras {
    let mut extras = Extras::default();
    let mut position = 0;
    while let Some((kind, start, end)) = box_at(source, position, length) {
        match &kind {
            b"jp2h" => {
                let mut child = start;
                while let Some((kind, start, end)) = box_at(source, child, end) {
                    if &kind == b"res " {
                        let mut inner = start;
                        let (mut capture, mut display) = (None, None);
                        while let Some((kind, start, end)) = box_at(source, inner, end) {
                            match &kind {
                                b"resc" => capture = resolution(source, start, end),
                                b"resd" => display = resolution(source, start, end),
                                _ => {}
                            }
                            inner = end;
                        }
                        extras.dpi = capture.or(display);
                    } else if &kind == b"pclr" && end - start >= 4 {
                        // The number of entries, the number of columns, then the bits of each column minus
                        // one, with the top bit for signed values
                        let columns = read_bytes(source, start + 2, end.min(start + 3 + 255));
                        extras.palette = columns.and_then(|columns| {
                            let depths = columns.get(1..=usize::from(columns[0]))?;
                            (!depths.is_empty())
                                .then(|| (depths.len(), depths.iter().any(|depth| depth & 0x7F >= 8)))
                        });
                    }
                    child = end;
                }
            }
            b"uuid" if end - start > 16 => {
                let mut id = [0u8; 16];
                let known = source.seek(SeekFrom::Start(start)).is_ok() && source.read_exact(&mut id).is_ok();
                if known && id == EXIF_UUID && extras.exif.is_none() {
                    // Some writers put the JPEG prefix in front of the TIFF structure
                    extras.exif = read_bytes(source, start + 16, end).map(|exif| {
                        match exif.strip_prefix(b"Exif\0\0") {
                            Some(tiff) => tiff.to_vec(),
                            None => exif,
                        }
                    });
                } else if known && id == XMP_UUID && extras.xmp.is_none() {
                    extras.xmp = read_bytes(source, start + 16, end);
                }
            }
            _ => {}
        }
        position = end;
    }
    extras
}

/// The colors of the samples of a file.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum Colors {
    Gray,
    Rgb,
    Cmyk,
}

/// What the boxes in front of the codestream say.
pub(crate) struct Header<'a> {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) components: u16,
    pub(crate) depth: u8,
    pub(crate) colors: Colors,
    /// The last component is alpha.
    pub(crate) alpha: bool,
    pub(crate) icc: Option<&'a [u8]>,
    pub(crate) dpi: (f64, f64),
    pub(crate) exif: Option<&'a [u8]>,
    pub(crate) xmp: Option<&'a [u8]>,
}

fn boxed(kind: &[u8; 4], contents: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(contents.len() + 16);
    match u32::try_from(contents.len() + 8) {
        Ok(length) => bytes.extend_from_slice(&length.to_be_bytes()),
        Err(_) => bytes.extend_from_slice(&1u32.to_be_bytes()),
    }
    bytes.extend_from_slice(kind);
    if contents.len() + 8 > u32::MAX as usize {
        bytes.extend_from_slice(&(contents.len() as u64 + 16).to_be_bytes());
    }
    bytes.extend_from_slice(contents);
    bytes
}

/// Finds the fraction of two 16-bit numbers that is closest to a number, by continued fractions.
fn approximate(target: f64) -> Option<(u16, u16)> {
    let (mut before, mut last) = ((0u64, 1u64), (1u64, 0u64));
    let (mut rest, mut best) = (target, None);
    for _ in 0..40 {
        let whole = rest.floor();
        if !(0.0..=65535.0).contains(&whole) {
            break;
        }
        let next = (whole as u64 * last.0 + before.0, whole as u64 * last.1 + before.1);
        if next.0 > 65535 || next.1 > 65535 {
            break;
        }
        (before, last) = (last, next);
        if next.0 > 0 {
            best = Some((next.0 as u16, next.1 as u16));
        }
        let part = rest - whole;
        if part < 1e-12 {
            break;
        }
        rest = 1.0 / part;
    }
    best
}

/// Makes the fraction and power of ten of a resolution box from dots per inch: the ones that come closest,
/// which for the usual resolutions is exactly.
fn fraction(dpi: f64) -> Option<(u16, u16, i8)> {
    let per_meter = dpi / INCH;
    if !per_meter.is_finite() || per_meter <= 0.0 {
        return None;
    }
    let mut best: Option<(f64, (u16, u16, i8))> = None;
    for exponent in [0i8, 1, 2, 3, 4, 5, 6, -1, -2, -3, -4] {
        let target = per_meter / 10f64.powi(i32::from(exponent));
        let Some((numerator, denominator)) = approximate(target) else { continue };
        let error = (f64::from(numerator) / f64::from(denominator) - target).abs() / target;
        if best.is_none_or(|(least, _)| error < least * 0.999) {
            best = Some((error, (numerator, denominator, exponent)));
        }
    }
    best.map(|(_, fraction)| fraction)
}

/// Writes the boxes of a JP2 file up to and including the header of the codestream box, and returns the
/// position of that header in what was written. The codestream box is left to run to the end of the file;
/// its header takes the length when the length is known and fits (see [`finish_codestream`]).
pub(crate) fn write_header(sink: &mut dyn Write, header: &Header) -> io::Result<u64> {
    let mut file = SIGNATURE.to_vec();
    file.extend(boxed(b"ftyp", b"jp2 \0\0\0\0jp2 "));

    let mut image = Vec::new();
    image.extend_from_slice(&header.height.to_be_bytes());
    image.extend_from_slice(&header.width.to_be_bytes());
    image.extend_from_slice(&header.components.to_be_bytes());
    // Bits minus one, unsigned; compression type 7; colors known; no intellectual property box
    image.extend_from_slice(&[header.depth - 1, 7, 0, 0]);
    let mut boxes = boxed(b"ihdr", &image);

    let mut color = Vec::new();
    match header.icc {
        Some(icc) => {
            color.extend_from_slice(&[2, 0, 0]);
            color.extend_from_slice(icc);
        }
        None => {
            color.extend_from_slice(&[1, 0, 0]);
            let space: u32 = match header.colors {
                Colors::Cmyk => 12,
                Colors::Rgb => 16,
                Colors::Gray => 17,
            };
            color.extend_from_slice(&space.to_be_bytes());
        }
    }
    boxes.extend(boxed(b"colr", &color));

    if header.alpha {
        // Each component is the color of its number, but the last, which is the opacity of all of them
        let mut channels = header.components.to_be_bytes().to_vec();
        for component in 0..header.components {
            let last = component == header.components - 1;
            let (kind, association) = if last { (1u16, 0u16) } else { (0, component + 1) };
            for field in [component, kind, association] {
                channels.extend_from_slice(&field.to_be_bytes());
            }
        }
        boxes.extend(boxed(b"cdef", &channels));
    }

    if let (Some(horizontal), Some(vertical)) = (fraction(header.dpi.0), fraction(header.dpi.1)) {
        let mut capture = Vec::new();
        for field in [vertical.0, vertical.1, horizontal.0, horizontal.1] {
            capture.extend_from_slice(&field.to_be_bytes());
        }
        capture.extend_from_slice(&[vertical.2 as u8, horizontal.2 as u8]);
        boxes.extend(boxed(b"res ", &boxed(b"resc", &capture)));
    }
    file.extend(boxed(b"jp2h", &boxes));

    for (id, contents) in [(EXIF_UUID, header.exif), (XMP_UUID, header.xmp)] {
        if let Some(contents) = contents {
            let mut data = id.to_vec();
            data.extend_from_slice(contents);
            file.extend(boxed(b"uuid", &data));
        }
    }
    let position = file.len() as u64;
    file.extend_from_slice(b"\0\0\0\0jp2c");
    sink.write_all(&file)?;
    Ok(position)
}

/// Writes the length of the codestream box into its header at `position`, when it fits there, and returns
/// to the end of the file. A longer codestream stays a box that runs to the end of the file.
pub(crate) fn finish_codestream<S: Write + Seek + ?Sized>(sink: &mut S, position: u64) -> io::Result<()> {
    let end = sink.stream_position()?;
    if let Ok(length) = u32::try_from(end - position) {
        sink.seek(SeekFrom::Start(position))?;
        sink.write_all(&length.to_be_bytes())?;
        sink.seek(SeekFrom::Start(end))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn what_is_written_is_read_back() {
        let header = Header {
            width: 640,
            height: 480,
            components: 4,
            depth: 8,
            colors: Colors::Rgb,
            alpha: true,
            icc: None,
            dpi: (300.0, 72.0),
            exif: Some(b"II*\0exif"),
            xmp: Some(b"<xmp/>"),
        };
        let mut file = Cursor::new(Vec::new());
        let position = write_header(&mut file, &header).unwrap_or_default();
        assert_eq!(&file.get_ref()[position as usize..], b"\0\0\0\0jp2c");
        file.write_all(&[0xFF; 100]).unwrap_or_default();
        finish_codestream(&mut file, position).unwrap_or_default();
        assert_eq!(file.get_ref()[position as usize..position as usize + 4], 108u32.to_be_bytes());
        let length = file.get_ref().len() as u64;
        let extras = read_extras(&mut file, length);
        assert_eq!(extras.dpi, Some((300.0, 72.0)));
        assert_eq!(extras.exif.as_deref(), Some(&b"II*\0exif"[..]));
        assert_eq!(extras.xmp.as_deref(), Some(&b"<xmp/>"[..]));
    }

    #[test]
    fn resolutions_keep_their_digits() {
        for dpi in [1.0, 25.4, 72.0, 96.0, 150.0, 300.0, 600.0, 1200.0, 2540.0, 100_000.0] {
            let (numerator, denominator, exponent) = fraction(dpi).unwrap_or_default();
            let back = f64::from(numerator) / f64::from(denominator) * 10f64.powi(i32::from(exponent)) * INCH;
            assert!((back - dpi).abs() / dpi < 1e-9, "{dpi} came back as {back}");
        }
        assert!(fraction(0.0).is_none() && fraction(f64::NAN).is_none());
    }

    #[test]
    fn boxes_that_lead_nowhere_end_the_search() {
        let mut junk = Cursor::new(b"\0\0\0\x08uuid\xFF\xFF\xFF\xFFjp2h\0\0\0\x01".to_vec());
        let extras = read_extras(&mut junk, 20);
        assert!(extras.exif.is_none() && extras.xmp.is_none() && extras.dpi.is_none());
    }
}
