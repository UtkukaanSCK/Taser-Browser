//! The picture behind the new tab page: what is accepted of the file the
//! user picked, and the copy of it kept in the profile.
//!
//! The file is untrusted. Before anything decodes it, its size is capped, its
//! type is told by its bytes (PNG, JPEG or WebP and nothing else: SVG is a
//! document, not a picture), its width, height and pixel count are read from
//! its own header and capped, and an animated or cut-off file is refused.
//! Only then does Windows' codec for exactly that type read it
//! (`native::decode_picture`, which caps what the codec reports again), and
//! what is kept is a JPEG Taser wrote itself. The path picked is not kept.

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use crate::theme::Rgb;

/// The kept copy's name in the data folder.
pub const FILE_NAME: &str = "newtab-background.jpg";

/// What the kept copy's `data:` URL starts with (the only shape the new tab
/// page takes).
pub const DATA_PREFIX: &str = "data:image/jpeg;base64,";

/// A picked file larger than this is not read.
pub const MAX_SOURCE_BYTES: u64 = 25 * 1024 * 1024;
/// Largest width or height accepted, in pixels.
pub const MAX_SIDE: u32 = 16_384;
/// Most pixels accepted. It bounds what Windows' codec may hold while it
/// reads, which can be well over the 4 bytes a pixel Taser asks of it: an
/// interlaced PNG of 16 bits a channel has 8 bytes a pixel to keep, and a
/// progressive JPEG its coefficients, for the whole picture, whatever size
/// is asked for.
pub const MAX_PIXELS: u64 = 50_000_000;
/// Scans a JPEG may have. A decoder goes over the whole picture for each, so
/// a file of thousands of them is work without end; progressive files have
/// about ten.
const MAX_JPEG_SCANS: usize = 100;
/// Longest side of the kept copy, then the sides tried when the copy at
/// that one is over `MAX_KEPT_BYTES`.
pub const KEPT_SIDES: [u32; 3] = [2560, 1920, 1280];
/// Largest copy kept. It goes into the script of every new tab, as base64.
pub const MAX_KEPT_BYTES: usize = 3 * 1024 * 1024;

const PNG_SIGNATURE: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Png,
    Jpeg,
    Webp,
}

/// Why a picked file was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// Not a still PNG, JPEG or WebP picture that can be read in full.
    NotAPicture,
    TooLarge,
    /// The picture is good; the copy could not be written.
    NotSaved,
}

/// What a file's own header says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub kind: Kind,
    pub width: u32,
    pub height: u32,
    /// The EXIF orientation of a JPEG, 1 to 8; 1 (upright) for the rest.
    pub orientation: u8,
}

/// A decoded picture: `width` x `height` pixels of blue, green and red.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bgr {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Bgr {
    /// None unless there are three bytes for every pixel and at least one.
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Option<Self> {
        let len = usize::try_from(width).ok()?.checked_mul(usize::try_from(height).ok()?)?.checked_mul(3)?;
        (len > 0 && len == pixels.len()).then_some(Self { width, height, pixels })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// The picture turned the way EXIF orientation `orientation` says.
    pub fn oriented(self, orientation: u8) -> Self {
        if !(2..=8).contains(&orientation) {
            return self;
        }
        // (`new` checked that these fit and that the pixels are there.)
        let (w, h) = (self.width as usize, self.height as usize);
        let turned = orientation >= 5;
        let (out_w, out_h) = if turned { (h, w) } else { (w, h) };
        let mut pixels = Vec::with_capacity(self.pixels.len());
        for y in 0..out_h {
            for x in 0..out_w {
                let (from_x, from_y) = match orientation {
                    2 => (w - 1 - x, y),
                    3 => (w - 1 - x, h - 1 - y),
                    4 => (x, h - 1 - y),
                    5 => (y, x),
                    6 => (y, h - 1 - x),
                    7 => (w - 1 - y, h - 1 - x),
                    _ => (w - 1 - y, x),
                };
                let at = (from_y * w + from_x) * 3;
                pixels.extend_from_slice(&self.pixels[at..at + 3]);
            }
        }
        let (width, height) = if turned { (self.height, self.width) } else { (self.width, self.height) };
        Self { width, height, pixels }
    }
}

/// Refuses a size no picture here may have.
pub fn within_limits(width: u32, height: u32) -> Result<(), Problem> {
    if width == 0 || height == 0 {
        Err(Problem::NotAPicture)
    } else if width > MAX_SIDE || height > MAX_SIDE || u64::from(width) * u64::from(height) > MAX_PIXELS {
        Err(Problem::TooLarge)
    } else {
        Ok(())
    }
}

/// `width` x `height` made smaller, if need be, so that neither side is over
/// `max_side`.
pub fn fit(width: u32, height: u32, max_side: u32) -> (u32, u32) {
    let long = width.max(height);
    if long <= max_side {
        return (width, height);
    }
    let scale = |side: u32| {
        let side = (u64::from(side) * u64::from(max_side) + u64::from(long / 2)) / u64::from(long);
        // (At most `max_side`: `side` is at most `long`.)
        u32::try_from(side).map_or(max_side, |s| s.max(1))
    };
    (scale(width), scale(height))
}

/// What `bytes` are, by their header: a still picture of an accepted type and
/// size.
pub fn check(bytes: &[u8]) -> Result<Header, Problem> {
    let header = if bytes.starts_with(PNG_SIGNATURE) {
        png(bytes)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        jpeg(bytes)
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        webp(bytes)
    } else {
        None
    };
    let header = header.ok_or(Problem::NotAPicture)?;
    within_limits(header.width, header.height)?;
    Ok(header)
}

fn array<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    array(bytes, at).map(u16::from_be_bytes)
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    array(bytes, at).map(u32::from_be_bytes)
}

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    array(bytes, at).map(u16::from_le_bytes)
}

fn le24(bytes: &[u8], at: usize) -> Option<u32> {
    array::<3>(bytes, at).map(|[a, b, c]| u32::from_le_bytes([a, b, c, 0]))
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    array(bytes, at).map(u32::from_le_bytes)
}

/// Walks the chunks: IHDR first and once, no `acTL` (an animated PNG), some
/// image data, and IEND in the file.
fn png(bytes: &[u8]) -> Option<Header> {
    let mut at = PNG_SIGNATURE.len();
    let mut size = None;
    let mut data = false;
    loop {
        let length = usize::try_from(be32(bytes, at)?).ok()?;
        let name: [u8; 4] = array(bytes, at.checked_add(4)?)?;
        let body = at.checked_add(8)?;
        // The chunk ends with its CRC.
        let end = body.checked_add(length)?.checked_add(4)?;
        if end > bytes.len() {
            return None;
        }
        match &name {
            b"IHDR" if at == PNG_SIGNATURE.len() && length == 13 => {
                size = Some((be32(bytes, body)?, be32(bytes, body.checked_add(4)?)?));
            }
            b"IHDR" | b"acTL" => return None,
            _ if size.is_none() => return None,
            b"IDAT" => data = true,
            b"IEND" => {
                let (width, height) = size.filter(|_| data)?;
                return Some(Header { kind: Kind::Png, width, height, orientation: 1 });
            }
            _ => {}
        }
        at = end;
    }
}

/// Walks the markers to the end of the image: one frame header, before the
/// first scan, at most `MAX_JPEG_SCANS` scans, and an end marker.
fn jpeg(bytes: &[u8]) -> Option<Header> {
    // Past the start-of-image marker.
    let mut at = 2usize;
    let mut size = None;
    let mut orientation = 1;
    let mut scans = 0usize;
    loop {
        if scans == 0 {
            if *bytes.get(at)? != 0xFF {
                return None;
            }
        } else {
            // In a scan's data, and after it: the next marker is looked for,
            // as a decoder does.
            at = at.checked_add(bytes.get(at..)?.iter().position(|&b| b == 0xFF)?)?;
        }
        // Any number of fill bytes may come before the marker.
        while *bytes.get(at)? == 0xFF {
            at = at.checked_add(1)?;
        }
        let marker = *bytes.get(at)?;
        at = at.checked_add(1)?;
        match marker {
            // Markers that stand alone.
            0x01 | 0xD0..=0xD7 => continue,
            // An 0xFF of a scan's data, which is written with a zero after it.
            0x00 if scans > 0 => continue,
            // The end. What a file has after it (a phone's second picture,
            // say) is not this one's.
            0xD9 if scans > 0 => {
                let (width, height) = size?;
                return Some(Header { kind: Kind::Jpeg, width, height, orientation });
            }
            // A second start, the end before any scan, the hierarchical kind,
            // which has more than one frame, and the reserved markers: a
            // decoder that meets one where it looks for a restart goes on to
            // the next marker rather than past its length, and so finds scans
            // hidden in what would be skipped here.
            0x00 | 0x02..=0xBF | 0xD8 | 0xD9 | 0xDE | 0xDF => return None,
            _ => {}
        }
        // The length counts its own two bytes.
        let length = usize::from(be16(bytes, at)?);
        let body = bytes.get(at.checked_add(2)?..at.checked_add(length)?)?;
        at = at.checked_add(length)?;
        match marker {
            // The frame headers: all of C0..CF but C4, C8 and CC.
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                if size.is_some() || scans > 0 {
                    return None;
                }
                size = Some((u32::from(be16(body, 3)?), u32::from(be16(body, 1)?)));
            }
            0xE1 if scans == 0 => {
                if let Some(tiff) = body.strip_prefix(b"Exif\0\0") {
                    orientation = exif_orientation(tiff).unwrap_or(orientation);
                }
            }
            // A scan's header: its data follows.
            0xDA => {
                size?;
                scans += 1;
                if scans > MAX_JPEG_SCANS {
                    return None;
                }
            }
            _ => {}
        }
    }
}

/// The orientation (tag 0x0112) in the first directory of EXIF's TIFF data.
fn exif_orientation(tiff: &[u8]) -> Option<u8> {
    let little = match tiff.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let short = |at| if little { le16(tiff, at) } else { be16(tiff, at) };
    let long = |at| if little { le32(tiff, at) } else { be32(tiff, at) };
    if short(2)? != 42 {
        return None;
    }
    let directory = usize::try_from(long(4)?).ok()?;
    for entry in 0..usize::from(short(directory)?) {
        let at = directory.checked_add(2)?.checked_add(entry.checked_mul(12)?)?;
        if short(at)? == 0x0112 {
            let value = u8::try_from(short(at.checked_add(8)?)?).ok()?;
            return (1..=8).contains(&value).then_some(value);
        }
    }
    None
}

/// Walks the RIFF chunks: one still image, of the canvas's size when the file
/// states a canvas, and nothing that animates.
fn webp(bytes: &[u8]) -> Option<Header> {
    let end = usize::try_from(le32(bytes, 4)?).ok()?.checked_add(8)?;
    // A file shorter than it says is cut off.
    let bytes = bytes.get(..end)?;
    // Past "RIFF", the length and "WEBP".
    let mut at = 12usize;
    let mut canvas = None;
    let mut image = None;
    while at < bytes.len() {
        let name: [u8; 4] = array(bytes, at)?;
        let length = usize::try_from(le32(bytes, at.checked_add(4)?)?).ok()?;
        let start = at.checked_add(8)?;
        let body = bytes.get(start..start.checked_add(length)?)?;
        match &name {
            b"VP8X" if at == 12 => {
                // Bit 1 of the flags: animated.
                if body.first()? & 0x02 != 0 {
                    return None;
                }
                canvas = Some((le24(body, 4)? + 1, le24(body, 7)? + 1));
            }
            b"VP8 " if image.is_none() => {
                // A frame tag of 3 bytes, then the start code.
                if body.get(3..6)? != [0x9D, 0x01, 0x2A] {
                    return None;
                }
                image = Some((u32::from(le16(body, 6)? & 0x3FFF), u32::from(le16(body, 8)? & 0x3FFF)));
            }
            b"VP8L" if image.is_none() => {
                if *body.first()? != 0x2F {
                    return None;
                }
                let bits = le32(body, 1)?;
                image = Some(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1));
            }
            b"VP8X" | b"VP8 " | b"VP8L" | b"ANIM" | b"ANMF" => return None,
            _ => {}
        }
        // A chunk of odd length is padded to an even one.
        at = start.checked_add(length)?.checked_add(length & 1)?;
    }
    let (width, height) = image?;
    if canvas.is_some_and(|c| c != (width, height)) {
        return None;
    }
    Some(Header { kind: Kind::Webp, width, height, orientation: 1 })
}

/// The bytes of the file at `path`, if it is a file of at most `max`.
fn read_capped(path: &Path, max: u64) -> Result<Vec<u8>, Problem> {
    let unread = |e: std::io::Error| {
        log!("a picture cannot be read: {e}");
        Problem::NotAPicture
    };
    let file = std::fs::File::open(path).map_err(unread)?;
    let meta = file.metadata().map_err(unread)?;
    if !meta.is_file() {
        return Err(Problem::NotAPicture);
    }
    if meta.len() > max {
        return Err(Problem::TooLarge);
    }
    // (The file may have grown since: one byte more than allowed tells.)
    let mut bytes = Vec::new();
    file.take(max.saturating_add(1)).read_to_end(&mut bytes).map_err(unread)?;
    if u64::try_from(bytes.len()).is_ok_and(|len| len <= max) { Ok(bytes) } else { Err(Problem::TooLarge) }
}

/// The copy to keep of the picture in `bytes`: a JPEG, upright, no larger
/// than `KEPT_SIDES[0]` a side nor than `MAX_KEPT_BYTES`.
fn copy_of(bytes: &[u8]) -> Result<Vec<u8>, Problem> {
    let header = check(bytes)?;
    let [largest, smaller @ ..] = KEPT_SIDES;
    // The file is decoded once: a smaller copy is made from the largest.
    let full = crate::native::decode_picture(bytes, header.kind, largest)?.oriented(header.orientation);
    let mut jpeg = crate::native::encode_jpeg(&full)?;
    for side in smaller {
        if jpeg.len() <= MAX_KEPT_BYTES {
            break;
        }
        jpeg = crate::native::encode_jpeg(&crate::native::scale_picture(&full, side)?)?;
    }
    if jpeg.len() <= MAX_KEPT_BYTES { Ok(jpeg) } else { Err(Problem::TooLarge) }
}

/// The kept copy, ready to show. No log shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    /// A `data:` URL, for the new tab page.
    pub url: String,
    /// The copy itself, for the strip (`wallpaper`).
    pub jpeg: Arc<[u8]>,
    /// The colour most of it has; None if Windows could not read it back.
    pub colour: Option<Rgb>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({} bytes)", self.jpeg.len())
    }
}

/// Side the copy is read back at to find its colour: plenty for that.
const SAMPLE_SIDE: u32 = 128;

/// The colour to theme by: the average of the fullest of 4096 cells of
/// colour space, a vivid pixel counting for more than a grey one, so that a
/// red flower is not lost in a slightly larger grey wall.
fn dominant(picture: &Bgr) -> Rgb {
    // For each cell: its weight, and its weighted sums of red, green and blue.
    let mut cells = vec![[0u64; 4]; 4096];
    for &[b, g, r] in picture.pixels().as_chunks::<3>().0 {
        let chroma = r.max(g).max(b) - r.min(g).min(b);
        let weight = 1 + u64::from(chroma / 16);
        let cell = usize::from(r >> 4) << 8 | usize::from(g >> 4) << 4 | usize::from(b >> 4);
        // (`cell` is made of three 4-bit numbers: under 4096.)
        let sums = &mut cells[cell];
        for (sum, value) in sums.iter_mut().zip([1, u64::from(r), u64::from(g), u64::from(b)]) {
            *sum += value * weight;
        }
    }
    let [weight, r, g, b] = cells.into_iter().max_by_key(|sums| sums[0]).unwrap_or_default();
    let mean = |sum: u64| u8::try_from(sum.checked_div(weight).unwrap_or(0)).unwrap_or(u8::MAX);
    Rgb([mean(r), mean(g), mean(b)])
}

/// The kept copy `jpeg` as it is shown. Decodes: never on the UI thread.
fn ready(jpeg: Vec<u8>) -> Picture {
    let colour = crate::native::decode_picture(&jpeg, Kind::Jpeg, SAMPLE_SIDE).ok().map(|p| dominant(&p));
    let mut url = String::with_capacity(DATA_PREFIX.len() + jpeg.len().div_ceil(3) * 4);
    url.push_str(DATA_PREFIX);
    crate::native::push_base64(&mut url, &jpeg);
    Picture { url, jpeg: jpeg.into(), colour }
}

/// Takes the picture at `source`: checks it, writes the copy into `dir` and
/// gives it back ready to show. Reads, decodes and writes: never on the UI
/// thread.
pub fn keep(source: &Path, dir: &Path) -> Result<Picture, Problem> {
    let jpeg = copy_of(&read_capped(source, MAX_SOURCE_BYTES)?)?;
    let path = dir.join(FILE_NAME);
    crate::store::write_atomic(&path, &jpeg, false).map_err(|e| {
        log!("the new tab picture cannot be saved: {e}");
        // (A part-written file is not left behind. A failure is logged.)
        let _ = crate::store::remove_copies(&path);
        Problem::NotSaved
    })?;
    Ok(ready(jpeg))
}

/// What `load` finds in the data folder.
#[derive(PartialEq, Eq)]
pub enum Found {
    Nothing,
    /// A file is there and cannot be shown; why is logged.
    Unreadable,
    Picture(Picture),
}

// (By hand: no log shows the picture.)
impl std::fmt::Debug for Found {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Nothing => f.write_str("Nothing"),
            Self::Unreadable => f.write_str("Unreadable"),
            Self::Picture(picture) => picture.fmt(f),
        }
    }
}

/// The copy kept in `dir`, and only a file that is what Taser writes there.
/// Also deletes what an unfinished write left. Never on the UI thread, and
/// never while `keep` runs on the same folder.
pub fn load(dir: &Path) -> Found {
    let path = dir.join(FILE_NAME);
    // (A failure is logged.)
    let _ = crate::store::remove_copies(&path);
    if matches!(path.try_exists(), Ok(false)) {
        return Found::Nothing;
    }
    let kept = read_capped(&path, MAX_KEPT_BYTES as u64).and_then(|bytes| {
        let header = check(&bytes)?;
        let ours = header.kind == Kind::Jpeg && header.width.max(header.height) <= KEPT_SIDES[0];
        if ours { Ok(ready(bytes)) } else { Err(Problem::NotAPicture) }
    });
    match kept {
        Ok(picture) => Found::Picture(picture),
        Err(problem) => {
            log!("the kept new tab picture cannot be shown: {problem:?}");
            Found::Unreadable
        }
    }
}

/// Deletes the copy kept in `dir`. Never on the UI thread.
pub fn remove(dir: &Path) -> std::io::Result<()> {
    let path = dir.join(FILE_NAME);
    let copies = crate::store::remove_copies(&path);
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => copies,
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::store::tests::temp_dir;

    fn chunk(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = u32::try_from(body.len()).unwrap().to_be_bytes().to_vec();
        out.extend_from_slice(name);
        out.extend_from_slice(body);
        // The CRC is the codec's to check.
        out.extend_from_slice(&[0; 4]);
        out
    }

    fn png_of(width: u32, height: u32, extra: &[u8; 4]) -> Vec<u8> {
        let mut header = width.to_be_bytes().to_vec();
        header.extend_from_slice(&height.to_be_bytes());
        header.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut png = PNG_SIGNATURE.to_vec();
        png.extend(chunk(b"IHDR", &header));
        png.extend(chunk(extra, &[0; 8]));
        png.extend(chunk(b"IDAT", &[1, 2, 3]));
        png.extend(chunk(b"IEND", &[]));
        png
    }

    fn jpeg_of(width: u16, height: u16, orientation: Option<u8>) -> Vec<u8> {
        let segment = |marker: u8, body: &[u8]| {
            let mut out = vec![0xFF, marker];
            out.extend_from_slice(&u16::try_from(body.len() + 2).unwrap().to_be_bytes());
            out.extend_from_slice(body);
            out
        };
        let mut jpeg = vec![0xFF, 0xD8];
        if let Some(o) = orientation {
            let mut exif = b"Exif\0\0MM\0*\0\0\0\x08".to_vec();
            exif.extend_from_slice(&[0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, o, 0, 0, 0, 0, 0, 0]);
            jpeg.extend(segment(0xE1, &exif));
        }
        let mut frame = vec![8];
        frame.extend_from_slice(&height.to_be_bytes());
        frame.extend_from_slice(&width.to_be_bytes());
        frame.extend_from_slice(&[1, 1, 0x11, 0]);
        jpeg.extend(segment(0xC0, &frame));
        jpeg.extend(segment(0xDA, &[1, 1, 0, 0, 63, 0]));
        jpeg.extend_from_slice(&[0x12, 0xFF, 0x00, 0x34, 0xFF, 0xD9]);
        jpeg
    }

    fn webp_of(chunks: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut body = b"WEBP".to_vec();
        for (name, data) in chunks {
            body.extend_from_slice(*name);
            body.extend_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
            body.extend_from_slice(data);
            if data.len() % 2 == 1 {
                body.push(0);
            }
        }
        let mut webp = b"RIFF".to_vec();
        webp.extend_from_slice(&u32::try_from(body.len()).unwrap().to_le_bytes());
        webp.extend(body);
        webp
    }

    fn lossless(width: u32, height: u32) -> Vec<u8> {
        let bits = (width - 1) | ((height - 1) << 14);
        let mut data = vec![0x2F];
        data.extend_from_slice(&bits.to_le_bytes());
        data
    }

    fn lossy(width: u16, height: u16) -> Vec<u8> {
        let mut data = vec![0, 0, 0, 0x9D, 0x01, 0x2A];
        data.extend_from_slice(&width.to_le_bytes());
        data.extend_from_slice(&height.to_le_bytes());
        data
    }

    fn canvas(flags: u8, width: u32, height: u32) -> Vec<u8> {
        let mut data = vec![flags, 0, 0, 0];
        data.extend_from_slice(&(width - 1).to_le_bytes()[..3]);
        data.extend_from_slice(&(height - 1).to_le_bytes()[..3]);
        data
    }

    fn header(kind: Kind, width: u32, height: u32, orientation: u8) -> Result<Header, Problem> {
        Ok(Header { kind, width, height, orientation })
    }

    #[test]
    fn still_png_jpeg_and_webp_are_told_by_their_bytes() {
        assert_eq!(check(&png_of(640, 480, b"tEXt")), header(Kind::Png, 640, 480, 1));
        assert_eq!(check(&jpeg_of(640, 480, None)), header(Kind::Jpeg, 640, 480, 1));
        assert_eq!(check(&jpeg_of(640, 480, Some(6))), header(Kind::Jpeg, 640, 480, 6));
        // An orientation outside 1 to 8 is no orientation.
        assert_eq!(check(&jpeg_of(640, 480, Some(9))), header(Kind::Jpeg, 640, 480, 1));
        let lossless_file = webp_of(&[(b"VP8L", lossless(640, 480))]);
        assert_eq!(check(&lossless_file), header(Kind::Webp, 640, 480, 1));
        let extended = webp_of(&[(b"VP8X", canvas(0x10, 640, 480)), (b"ALPH", vec![1]), (b"VP8 ", lossy(640, 480))]);
        assert_eq!(check(&extended), header(Kind::Webp, 640, 480, 1));
    }

    #[test]
    fn everything_else_is_not_a_picture() {
        let animated_flag = webp_of(&[(b"VP8X", canvas(0x02, 8, 8)), (b"VP8 ", lossy(8, 8))]);
        let animated_chunk = webp_of(&[(b"VP8X", canvas(0, 8, 8)), (b"ANIM", vec![0; 6]), (b"VP8 ", lossy(8, 8))]);
        let other_canvas = webp_of(&[(b"VP8X", canvas(0, 8, 8)), (b"VP8 ", lossy(9, 8))]);
        let two_images = webp_of(&[(b"VP8 ", lossy(8, 8)), (b"VP8L", lossless(8, 8))]);
        let no_image = webp_of(&[(b"EXIF", vec![0; 4])]);
        let mut no_end_marker = jpeg_of(8, 8, None);
        no_end_marker.truncate(no_end_marker.len() - 2);
        let mut two_frames = jpeg_of(8, 8, None);
        let frame: Vec<u8> = two_frames[2..15].to_vec();
        two_frames.splice(2..2, frame);
        let mut bad_length = png_of(8, 8, b"tEXt");
        bad_length.splice(33..37, u32::MAX.to_be_bytes());
        for (name, bytes) in [
            ("empty", Vec::new()),
            ("svg", b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec()),
            ("gif", b"GIF89a\x01\0\x01\0\0\0\0;".to_vec()),
            ("bmp", b"BM\0\0\0\0\0\0\0\0".to_vec()),
            ("animated png", png_of(8, 8, b"acTL")),
            ("second png header", png_of(8, 8, b"IHDR")),
            ("png chunk longer than the file", bad_length),
            ("jpeg with no end", no_end_marker),
            ("jpeg with two frames", two_frames),
            ("jpeg of a marker only", vec![0xFF, 0xD8, 0xFF, 0xD9]),
            ("animated webp flag", animated_flag),
            ("animated webp chunk", animated_chunk),
            ("webp canvas of another size", other_canvas),
            ("webp with two images", two_images),
            ("webp with no image", no_image),
            ("png of no width", png_of(0, 8, b"tEXt")),
        ] {
            assert_eq!(check(&bytes), Err(Problem::NotAPicture), "{name}");
        }
    }

    /// Every cut of a good file, and a byte changed anywhere in it, is read
    /// or refused; none panics.
    #[test]
    fn damaged_headers_never_panic() {
        let files = [
            png_of(8, 8, b"tEXt"),
            jpeg_of(8, 8, Some(3)),
            webp_of(&[(b"VP8X", canvas(0, 8, 8)), (b"VP8L", lossless(8, 8))]),
        ];
        for file in files {
            for end in 0..file.len() {
                assert!(check(&file[..end]).is_err(), "cut at {end}");
            }
            for at in 0..file.len() {
                for value in [0x00, 0x01, 0x7F, 0xFF] {
                    let mut damaged = file.clone();
                    damaged[at] = value;
                    let _ = check(&damaged);
                }
            }
        }
    }

    /// `jpeg_of` with `scans` scans, a table between them as a progressive
    /// file has.
    fn scanned(scans: usize) -> Vec<u8> {
        let mut jpeg = jpeg_of(8, 8, None);
        jpeg.truncate(jpeg.len() - 2);
        for _ in 1..scans {
            // (The table's bytes hold what would be an end and a scan.)
            jpeg.extend_from_slice(&[0xFF, 0xC4, 0, 6, 0xFF, 0xD9, 0xFF, 0xDA]);
            jpeg.extend_from_slice(&[0xFF, 0xDA, 0, 8, 1, 1, 0, 0, 63, 0, 0x12, 0xFF, 0x00, 0xFF, 0xD0, 0x34]);
        }
        jpeg.extend_from_slice(&[0xFF, 0xD9]);
        jpeg
    }

    #[test]
    fn a_jpeg_of_endless_scans_is_refused() {
        for scans in [1, 2, MAX_JPEG_SCANS] {
            assert_eq!(check(&scanned(scans)), header(Kind::Jpeg, 8, 8, 1), "{scans}");
        }
        assert_eq!(check(&scanned(MAX_JPEG_SCANS + 1)), Err(Problem::NotAPicture));
        // What follows the image's end is another's: a phone's second picture.
        let mut two_pictures = scanned(2);
        two_pictures.extend(scanned(MAX_JPEG_SCANS + 1));
        assert_eq!(check(&two_pictures), header(Kind::Jpeg, 8, 8, 1));
        // A frame header after a scan is a second frame.
        let mut late_frame = jpeg_of(8, 8, None);
        let frame: Vec<u8> = late_frame[2..15].to_vec();
        let end = late_frame.len() - 2;
        late_frame.splice(end..end, frame);
        assert_eq!(check(&late_frame), Err(Problem::NotAPicture));
    }

    /// Windows decodes the scans in such a marker's "segment", a thousand of
    /// them for ten seconds, so none of them may be skipped over.
    #[test]
    fn a_reserved_marker_cannot_hide_scans() {
        let scan = [0xFF, 0xDA, 0, 8, 1, 1, 0, 0, 63, 0, 0x12];
        let hidden = scan.repeat(MAX_JPEG_SCANS);
        for marker in 0x02..=0xBF {
            let mut jpeg = scanned(1);
            jpeg.truncate(jpeg.len() - 2);
            jpeg.extend_from_slice(&[0xFF, marker]);
            jpeg.extend_from_slice(&u16::try_from(hidden.len() + 2).unwrap().to_be_bytes());
            jpeg.extend_from_slice(&hidden);
            jpeg.extend_from_slice(&[0xFF, 0xD9]);
            assert_eq!(check(&jpeg), Err(Problem::NotAPicture), "FF {marker:02X}");
        }
    }

    #[test]
    fn the_size_is_capped_before_anything_decodes() {
        assert_eq!(check(&png_of(MAX_SIDE, 1, b"tEXt")), header(Kind::Png, MAX_SIDE, 1, 1));
        assert_eq!(check(&png_of(MAX_SIDE + 1, 1, b"tEXt")), Err(Problem::TooLarge));
        assert_eq!(check(&png_of(10_000, 5_000, b"tEXt")), header(Kind::Png, 10_000, 5_000, 1));
        assert_eq!(check(&png_of(10_000, 5_001, b"tEXt")), Err(Problem::TooLarge));
        assert_eq!(check(&png_of(u32::MAX, u32::MAX, b"tEXt")), Err(Problem::TooLarge));
        assert_eq!(check(&jpeg_of(u16::MAX, u16::MAX, None)), Err(Problem::TooLarge));
        let huge = webp_of(&[(b"VP8L", lossless(16_000, 16_000))]);
        assert_eq!(check(&huge), Err(Problem::TooLarge));
    }

    #[test]
    fn a_picture_is_fitted_to_the_side_and_keeps_its_shape() {
        assert_eq!(fit(800, 600, 2560), (800, 600));
        assert_eq!(fit(5120, 2880, 2560), (2560, 1440));
        assert_eq!(fit(3000, 4000, 2560), (1920, 2560));
        assert_eq!(fit(16_384, 1, 1280), (1280, 1));
        assert_eq!(fit(u32::MAX, u32::MAX, 1280), (1280, 1280));
    }

    #[test]
    fn the_dominant_colour_is_the_fullest_and_a_vivid_one_weighs_more() {
        // Blue, green, red: the order of the pixels `Bgr` keeps.
        let of = |pixels: &[([u8; 3], usize)]| {
            let bytes: Vec<u8> =
                pixels.iter().flat_map(|&(bgr, count)| std::iter::repeat_n(bgr, count)).flatten().collect();
            let count = u32::try_from(bytes.len() / 3).unwrap();
            dominant(&Bgr::new(count, 1, bytes).unwrap())
        };
        let grey = [128, 128, 128];
        let red = [0, 0, 255];
        assert_eq!(of(&[(grey, 10)]), Rgb([128, 128, 128]));
        assert_eq!(of(&[(red, 10)]), Rgb([255, 0, 0]));
        // A little more grey than red: red weighs more. Far more grey: grey.
        assert_eq!(of(&[(grey, 60), (red, 40)]), Rgb([255, 0, 0]));
        assert_eq!(of(&[(grey, 99), (red, 1)]), Rgb([128, 128, 128]));
    }

    #[test]
    fn exif_orientations_turn_the_picture() {
        // 2 x 3, each pixel's three bytes its number:
        //   0 1
        //   2 3
        //   4 5
        let numbered = |w, h, order: &[u8]| Bgr::new(w, h, order.iter().flat_map(|&n| [n; 3]).collect()).unwrap();
        let picture = numbered(2, 3, &[0, 1, 2, 3, 4, 5]);
        for (orientation, width, height, order) in [
            (1, 2, 3, [0, 1, 2, 3, 4, 5]),
            (2, 2, 3, [1, 0, 3, 2, 5, 4]),
            (3, 2, 3, [5, 4, 3, 2, 1, 0]),
            (4, 2, 3, [4, 5, 2, 3, 0, 1]),
            (5, 3, 2, [0, 2, 4, 1, 3, 5]),
            (6, 3, 2, [4, 2, 0, 5, 3, 1]),
            (7, 3, 2, [5, 3, 1, 4, 2, 0]),
            (8, 3, 2, [1, 3, 5, 0, 2, 4]),
        ] {
            let turned = picture.clone().oriented(orientation);
            assert_eq!(turned, numbered(width, height, &order), "orientation {orientation}");
        }
        assert_eq!(Bgr::new(2, 3, vec![0; 17]), None);
        assert_eq!(Bgr::new(0, 3, Vec::new()), None);
    }

    /// A real PNG of one colour, written with a stored (uncompressed) deflate
    /// block, so that Windows' codec reads it.
    #[cfg(windows)]
    pub fn real_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        fn crc(bytes: &[u8]) -> u32 {
            !bytes.iter().fold(u32::MAX, |crc, &b| {
                (0..8).fold(crc ^ u32::from(b), |c, _| if c & 1 == 1 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 })
            })
        }
        let part = |name: &[u8; 4], body: &[u8]| {
            let mut checked = name.to_vec();
            checked.extend_from_slice(body);
            let mut out = u32::try_from(body.len()).unwrap().to_be_bytes().to_vec();
            out.extend_from_slice(&checked);
            out.extend_from_slice(&crc(&checked).to_be_bytes());
            out
        };
        let mut row = vec![0u8];
        row.extend((0..width).flat_map(|_| rgba));
        let rows: Vec<u8> = (0..height).flat_map(|_| row.iter().copied()).collect();
        let mut header = width.to_be_bytes().to_vec();
        header.extend_from_slice(&height.to_be_bytes());
        header.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut png = PNG_SIGNATURE.to_vec();
        png.extend(part(b"IHDR", &header));
        png.extend(part(b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&rows, 1)));
        png.extend(part(b"IEND", &[]));
        png
    }

    #[cfg(windows)]
    #[test]
    fn a_picked_picture_is_kept_as_a_small_jpeg_and_read_back() {
        let dir = temp_dir("newtab-picture");
        let source = dir.join("picked.png");
        std::fs::write(&source, real_png(3000, 1000, [10, 20, 30, 255])).unwrap();
        let ready = keep(&source, &dir).unwrap();
        assert!(ready.url.starts_with(DATA_PREFIX));
        // The colour the interface can take from it.
        for (got, want) in ready.colour.unwrap().0.iter().zip([10u8, 20, 30]) {
            assert!(got.abs_diff(want) <= 3, "{got} for {want}");
        }
        let kept = std::fs::read(dir.join(FILE_NAME)).unwrap();
        assert_eq!(check(&kept), header(Kind::Jpeg, 2560, 853, 1));
        assert_eq!(*ready.jpeg, *kept);
        assert_eq!(load(&dir), Found::Picture(ready));
        // The colour survives the trip (JPEG rounds a little).
        let pixels = crate::native::decode_picture(&kept, Kind::Jpeg, 2560).unwrap();
        for (got, want) in pixels.pixels().iter().take(3).zip([30u8, 20, 10]) {
            assert!(got.abs_diff(want) <= 3, "{got} for {want}");
        }
        remove(&dir).unwrap();
        assert_eq!(load(&dir), Found::Nothing);
        remove(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A picture of noise, which does not compress, is over the limit at the
    /// largest side and is kept at a smaller one.
    #[cfg(windows)]
    #[test]
    fn a_copy_too_big_at_the_largest_side_is_made_smaller() {
        let mut seed = 0x2545_F491u32;
        let noise: Vec<u8> = (0..2560 * 2560 * 3)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed.to_le_bytes()[0]
            })
            .collect();
        let source = crate::native::encode_jpeg(&Bgr::new(2560, 2560, noise).unwrap()).unwrap();
        assert!(source.len() > MAX_KEPT_BYTES, "{}", source.len());
        let copy = copy_of(&source).unwrap();
        assert!(copy.len() <= MAX_KEPT_BYTES, "{}", copy.len());
        let kept = check(&copy).unwrap();
        assert!(kept.width == kept.height && KEPT_SIDES[1..].contains(&kept.width), "{kept:?}");
    }

    /// A copy that cannot be put in its place leaves no part of itself.
    #[cfg(windows)]
    #[test]
    fn a_copy_that_cannot_be_saved_leaves_no_part_behind() {
        let dir = temp_dir("newtab-picture-unsaved");
        let source = dir.join("picked.png");
        std::fs::write(&source, real_png(8, 8, [1, 2, 3, 255])).unwrap();
        // (A folder where the copy goes: the rename over it fails.)
        std::fs::create_dir(dir.join(FILE_NAME)).unwrap();
        assert_eq!(keep(&source, &dir), Err(Problem::NotSaved));
        assert!(!dir.join(format!("{FILE_NAME}.tmp")).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_part_written_copy_is_deleted_when_the_picture_is_read() {
        let dir = temp_dir("newtab-picture-stale");
        let stale = dir.join(format!("{FILE_NAME}.tmp"));
        std::fs::write(&stale, b"half").unwrap();
        assert_eq!(load(&dir), Found::Nothing);
        assert!(!stale.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A whole header over data the codec cannot read is refused, and nothing
    /// is written. (Windows' PNG codec shows what it can of damaged data
    /// rather than refusing it, so a PNG is not among these.)
    #[cfg(windows)]
    #[test]
    fn a_file_the_codec_cannot_read_leaves_nothing_behind() {
        let dir = temp_dir("newtab-picture-bad");
        let source = dir.join("picked.png");
        for bytes in [jpeg_of(8, 8, None), webp_of(&[(b"VP8L", lossless(8, 8))])] {
            std::fs::write(&source, bytes).unwrap();
            assert_eq!(keep(&source, &dir), Err(Problem::NotAPicture));
        }
        assert_eq!(keep(&dir.join("missing.png"), &dir), Err(Problem::NotAPicture));
        assert_eq!(keep(&dir, &dir), Err(Problem::NotAPicture));
        assert!(!dir.join(FILE_NAME).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_jpeg_of_the_kept_size_is_read_back() {
        let dir = temp_dir("newtab-picture-load");
        assert_eq!(load(&dir), Found::Nothing);
        for bytes in [png_of(8, 8, b"tEXt"), jpeg_of(4000, 8, None), b"<svg/>".to_vec()] {
            std::fs::write(dir.join(FILE_NAME), bytes).unwrap();
            assert_eq!(load(&dir), Found::Unreadable);
        }
        std::fs::write(dir.join(FILE_NAME), jpeg_of(8, 8, None)).unwrap();
        assert!(matches!(load(&dir), Found::Picture(p) if p.url.starts_with(DATA_PREFIX)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
