//! What a file is, judged by its content, and what is done to a picture before anyone gets it: everything that
//! says where or with what it was taken is cut out, a small copy and a blurhash are made, and pictures that
//! would be too much for a server or a reader are refused.
//!
//! The picture itself isn't encoded again, so it loses nothing and an animation stays one.
use std::io::Cursor;

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, metadata::Orientation};

/// The largest picture taken, in bytes: it is read into memory whole.
pub const MOST_BYTES: u64 = 25 * 1024 * 1024;
/// And in pixels, which is what decides how much memory and time it takes to decode.
const MOST_PIXELS: u64 = 40_000_000;
const MOST_SIDE: u32 = 16_384;
/// An animation: how many frames, and how many pixels in all of them.
const MOST_FRAMES: u64 = 2000;
const MOST_ANIMATED: u64 = 600_000_000;
/// The longer side of a small copy.
const THUMB: u32 = 800;

/// The type of a file, from how it begins. `None` for a picture that can't be cleaned of what it says about
/// its taking, which isn't taken at all.
pub fn sniff(start: &[u8]) -> Option<&'static str> {
    let at = |from: usize, what: &[u8]| start.get(from..from + what.len()) == Some(what);
    let brand = |names: &[&[u8; 4]]| at(4, b"ftyp") && names.iter().any(|name| at(8, *name));
    Some(match () {
        () if at(0, b"\x89PNG\r\n\x1a\n") => "image/png",
        () if at(0, b"\xff\xd8\xff") => "image/jpeg",
        () if at(0, b"GIF87a") || at(0, b"GIF89a") => "image/gif",
        () if at(0, b"RIFF") && at(8, b"WEBP") => "image/webp",
        () if at(0, b"II*\0") || at(0, b"MM\0*") => return None,
        () if brand(&[b"heic", b"heix", b"hevc", b"heim", b"heis", b"mif1", b"msf1", b"avif", b"avis"]) => return None,
        () if at(0, b"RIFF") && at(8, b"WAVE") => "audio/wav",
        () if at(0, b"OggS") => if start.windows(6).any(|part| part == b"theora") { "video/ogg" } else { "audio/ogg" },
        () if at(0, b"fLaC") => "audio/flac",
        () if at(0, b"ID3") || at(0, b"\xff\xfb") || at(0, b"\xff\xfa") || at(0, b"\xff\xf3") || at(0, b"\xff\xf2") || at(0, b"\xff\xe3") => "audio/mpeg",
        () if at(0, b"\xff\xf1") || at(0, b"\xff\xf9") => "audio/aac",
        () if at(0, b"\x1a\x45\xdf\xa3") && start.windows(4).any(|part| part == b"webm") => "video/webm",
        () if brand(&[b"M4A ", b"M4B "]) => "audio/mp4",
        () if brand(&[b"qt  "]) => "video/quicktime",
        () if at(4, b"ftyp") => "video/mp4",
        () => "application/octet-stream",
    })
}

pub struct Picture {
    /// The file to keep.
    pub bytes: Vec<u8>,
    /// As it is shown, so turned if the camera was.
    pub width: u32,
    pub height: u32,
    pub blur: String,
    pub thumb: Option<Vec<u8>>,
    pub animated: bool,
}

fn decoder(format: ImageFormat, bytes: &[u8]) -> Option<impl ImageDecoder + '_> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(MOST_SIDE), Some(MOST_SIDE), Some(MOST_PIXELS * 8));
    reader.limits(limits);
    reader.into_decoder().ok()
}

/// `None` for a picture that is broken or too much. Takes a while: not on the async threads.
pub fn prepare(kind: &str, file: &[u8]) -> Option<Picture> {
    let format = match kind {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::WebP,
        _ => return None,
    };
    // The size is in the header, so it is looked at before anything is made room for.
    let mut head = decoder(format, file)?;
    let (width, height) = head.dimensions();
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || pixels > MOST_PIXELS || width > MOST_SIDE || height > MOST_SIDE || head.total_bytes() > MOST_PIXELS * 4 {
        return None;
    }
    let orientation = head.orientation().unwrap_or(Orientation::NoTransforms);
    let (bytes, frames) = match format {
        ImageFormat::Png => clean_png(file, orientation)?,
        ImageFormat::Jpeg => (clean_jpeg(file, orientation)?, 1),
        ImageFormat::Gif => clean_gif(file)?,
        _ => clean_webp(file, orientation)?,
    };
    if frames > MOST_FRAMES || pixels.saturating_mul(frames) > MOST_ANIMATED {
        return None;
    }
    let animated = frames > 1;
    // The first frame. It has to decode, or it isn't a picture.
    let mut shown = DynamicImage::from_decoder(decoder(format, &bytes)?).ok()?;
    shown.apply_orientation(orientation);
    let (width, height) = (shown.width(), shown.height());
    let large = width.max(height) > THUMB;
    let small = if large { shown.thumbnail(THUMB, THUMB) } else { shown };
    let blur = blurhash(&small.thumbnail_exact(32, 32));
    let thumb = if animated || !(large || bytes.len() > 256 * 1024) { None } else { Some(encode(&small)?) };
    Some(Picture { bytes, width, height, blur, thumb, animated })
}

/// A cleaned picture so small that it fits into a message, as an address that holds it, of at most that length.
pub fn inline(kind: &str, bytes: &[u8], longest: usize) -> Option<(String, u32, u32)> {
    let format = match kind {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::WebP,
        _ => return None,
    };
    let mut head = decoder(format, bytes)?;
    let orientation = head.orientation().unwrap_or(Orientation::NoTransforms);
    let mut shown = DynamicImage::from_decoder(head).ok()?;
    shown.apply_orientation(orientation);
    // On white, as it has no see-through parts then.
    let mut flat = image::RgbaImage::from_pixel(shown.width(), shown.height(), image::Rgba([255; 4]));
    image::imageops::overlay(&mut flat, &shown.to_rgba8(), 0, 0);
    let flat = DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(flat).to_rgb8());
    [(480, 72), (400, 60), (320, 50), (200, 40)].into_iter().find_map(|(most, quality)| {
        let small = if flat.width().max(flat.height()) > most { flat.thumbnail(most, most) } else { flat.clone() };
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality).encode_image(&small).ok()?;
        let address = format!("data:image/jpeg;base64,{}", data_encoding::BASE64.encode(&out));
        (address.len() <= longest).then(|| (address, small.width(), small.height()))
    })
}

fn encode(picture: &DynamicImage) -> Option<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    if picture.color().has_alpha() {
        DynamicImage::ImageRgba8(picture.to_rgba8()).write_to(&mut out, ImageFormat::Png).ok()?;
    } else {
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82);
        encoder.encode_image(&picture.to_rgb8()).ok()?;
    }
    Some(out.into_inner())
}

/// The least EXIF there is: which way up, and nothing else.
fn turned(orientation: Orientation) -> Option<Vec<u8>> {
    let value = orientation.to_exif();
    (value != 1).then(|| [b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".as_slice(), &[value], b"\0\0\0\0\0\0"].concat())
}

/// Keeps what decoding needs, and colour. Everything else goes, and anything after the end, where phones hide
/// videos and second pictures that say where they were taken.
fn clean_jpeg(file: &[u8], orientation: Orientation) -> Option<Vec<u8>> {
    let mut out = vec![0xff, 0xd8];
    if let Some(exif) = turned(orientation) {
        let segment = [b"Exif\0\0".as_slice(), &exif].concat();
        out.extend([0xff, 0xe1]);
        out.extend((segment.len() as u16 + 2).to_be_bytes());
        out.extend(segment);
    }
    let mut at = 2;
    loop {
        if *file.get(at)? != 0xff {
            return None;
        }
        let marker = *file.get(at + 1)?;
        match marker {
            // Filling.
            0xff => {
                at += 1;
                continue;
            }
            0xd9 => break,
            0x01 | 0xd0..=0xd7 => {
                out.extend([0xff, marker]);
                at += 2;
                continue;
            }
            _ => {}
        }
        let length = usize::from(u16::from_be_bytes(file.get(at + 2..at + 4)?.try_into().ok()?));
        let segment = file.get(at..at + 2 + length)?;
        let inside = segment.get(4..)?;
        let keep = match marker {
            // JFIF and Adobe say how the colours are meant.
            0xe0 => inside.starts_with(b"JFIF\0"),
            0xee => inside.starts_with(b"Adobe"),
            0xe2 => inside.starts_with(b"ICC_PROFILE\0"),
            0xe1..=0xef | 0xfe => false,
            _ => true,
        };
        if keep {
            out.extend_from_slice(segment);
        }
        at += 2 + length;
        if marker == 0xda {
            // The pixels, up to the next marker that isn't part of them.
            let mut end = at;
            while !(*file.get(end)? == 0xff && !matches!(file.get(end + 1)?, 0x00 | 0xd0..=0xd7 | 0xff)) {
                end += 1;
            }
            out.extend_from_slice(&file[at..end]);
            at = end;
        }
    }
    out.extend([0xff, 0xd9]);
    Some(out)
}

fn crc(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0_u32, |mut crc, byte| {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0_u32.wrapping_sub(crc & 1));
        }
        crc
    })
}

/// The chunks that are kept, and how many frames there are.
fn clean_png(file: &[u8], orientation: Orientation) -> Option<(Vec<u8>, u64)> {
    const KEPT: [&[u8; 4]; 16] = [b"IHDR", b"PLTE", b"IDAT", b"IEND", b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"iCCP", b"sBIT", b"bKGD", b"pHYs", b"cICP", b"acTL", b"fcTL", b"fdAT"];
    let mut out = file.get(..8)?.to_vec();
    let (mut at, mut frames, mut exif) = (8, 0, turned(orientation));
    loop {
        let length = u32::from_be_bytes(file.get(at..at + 4)?.try_into().ok()?) as usize;
        let chunk = file.get(at..at.checked_add(length)?.checked_add(12)?)?;
        let kind: &[u8; 4] = chunk[4..8].try_into().ok()?;
        if kind == b"fcTL" {
            frames += 1;
        }
        if kind == b"IDAT" && let Some(exif) = exif.take() {
            out.extend((exif.len() as u32).to_be_bytes());
            let from = out.len();
            out.extend(b"eXIf");
            out.extend(exif);
            let sum = crc(&out[from..]);
            out.extend(sum.to_be_bytes());
        }
        if KEPT.contains(&kind) {
            out.extend_from_slice(chunk);
        }
        at += chunk.len();
        if kind == b"IEND" {
            return Some((out, frames.max(1)));
        }
    }
}

/// Keeps the pictures, their timing and the looping. Comments and applications' own notes go.
fn clean_gif(file: &[u8]) -> Option<(Vec<u8>, u64)> {
    /// The length of a list of blocks, each with its size first, ended by one of size 0.
    fn blocks(file: &[u8], from: usize) -> Option<usize> {
        let mut at = from;
        loop {
            let size = usize::from(*file.get(at)?);
            at += 1 + size;
            if size == 0 {
                return Some(at - from);
            }
        }
    }
    let table = |flags: u8| if flags & 0x80 != 0 { 3 << ((flags & 7) + 1) } else { 0 };
    let mut at = 13 + table(*file.get(10)?);
    let mut out = file.get(..at)?.to_vec();
    let mut frames = 0;
    loop {
        match *file.get(at)? {
            0x3b => break,
            0x21 => {
                let label = *file.get(at + 1)?;
                let length = 2 + blocks(file, at + 2)?;
                let part = file.get(at..at + length)?;
                let looping = label == 0xff && (part.get(3..14) == Some(b"NETSCAPE2.0") || part.get(3..14) == Some(b"ANIMEXTS1.0"));
                if label == 0xf9 || looping {
                    out.extend_from_slice(part);
                }
                at += length;
            }
            0x2c => {
                let local = table(*file.get(at + 9)?);
                let data = at + 10 + local + 1;
                let length = data - at + blocks(file, data)?;
                out.extend_from_slice(file.get(at..at + length)?);
                at += length;
                frames += 1;
            }
            _ => return None,
        }
    }
    out.push(0x3b);
    (frames > 0).then_some((out, frames))
}

/// One RIFF chunk at `at`: its name, its contents, and where the next one starts.
fn riff(file: &[u8], at: usize) -> Option<(&[u8; 4], &[u8], usize)> {
    let name = file.get(at..at + 4)?.try_into().ok()?;
    let length = u32::from_le_bytes(file.get(at + 4..at + 8)?.try_into().ok()?) as usize;
    let inside = file.get(at + 8..(at + 8).checked_add(length)?)?;
    Some((name, inside, at + 8 + length + (length & 1)))
}

fn put(out: &mut Vec<u8>, name: &[u8], inside: &[u8]) {
    out.extend(name);
    out.extend((inside.len() as u32).to_le_bytes());
    out.extend(inside);
    if inside.len() % 2 == 1 {
        out.push(0);
    }
}

fn clean_webp(file: &[u8], orientation: Orientation) -> Option<(Vec<u8>, u64)> {
    let end = (u32::from_le_bytes(file.get(4..8)?.try_into().ok()?) as usize + 8).min(file.len());
    let file = &file[..end];
    let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
    let exif = turned(orientation);
    let (mut at, mut frames, mut extended) = (12, 0, false);
    while at + 8 <= file.len() {
        let (name, inside, next) = riff(file, at)?;
        match name {
            b"VP8X" => {
                let mut flags = inside.to_vec();
                // Whether there is EXIF, and XMP.
                *flags.first_mut()? &= !0b0000_1100;
                if exif.is_some() {
                    flags[0] |= 0b0000_1000;
                }
                put(&mut out, name, &flags);
                extended = true;
            }
            b"VP8 " | b"VP8L" | b"ALPH" | b"ANIM" | b"ICCP" => put(&mut out, name, inside),
            b"ANMF" => {
                // A frame has chunks of its own inside, after sixteen bytes about where and how long.
                let mut frame = inside.get(..16)?.to_vec();
                let mut at = 16;
                while at + 8 <= inside.len() {
                    let (name, part, next) = riff(inside, at)?;
                    if matches!(name, b"VP8 " | b"VP8L" | b"ALPH") {
                        put(&mut frame, name, part);
                    }
                    at = next;
                }
                put(&mut out, name, &frame);
                frames += 1;
            }
            _ => {}
        }
        at = next;
    }
    if let Some(exif) = exif.filter(|_| extended) {
        put(&mut out, b"EXIF", &exif);
    }
    let length = (out.len() - 8) as u32;
    out[4..8].copy_from_slice(&length.to_le_bytes());
    Some((out, frames.max(1)))
}

const LETTERS: &[u8; 83] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz#$%*+,-.:;=?@[]^_{|}~";

fn base83(value: u32, length: u32, to: &mut String) {
    for place in (0..length).rev() {
        to.push(LETTERS[(value / 83_u32.pow(place) % 83) as usize] as char);
    }
}

fn linear(value: u8) -> f64 {
    let value = f64::from(value) / 255.0;
    if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
}

fn srgb(value: f64) -> u32 {
    let value = value.clamp(0.0, 1.0);
    let value = if value <= 0.003_130_8 { value * 12.92 } else { 1.055 * value.powf(1.0 / 2.4) - 0.055 };
    (value * 255.0 + 0.5) as u32
}

/// <https://blurha.sh>, four waves across and three down.
fn blurhash(picture: &DynamicImage) -> String {
    const ACROSS: u32 = 4;
    const DOWN: u32 = 3;
    let pixels = picture.to_rgb8();
    let (width, height) = pixels.dimensions();
    let mut waves = Vec::new();
    for j in 0..DOWN {
        for i in 0..ACROSS {
            let mut sum = [0.0; 3];
            for (x, y, pixel) in pixels.enumerate_pixels() {
                let wave = |at: u32, of: u32, count: u32| (std::f64::consts::PI * f64::from(count * at) / f64::from(of)).cos();
                let basis = wave(x, width, i) * wave(y, height, j);
                for (sum, value) in sum.iter_mut().zip(pixel.0) {
                    *sum += basis * linear(value);
                }
            }
            let scale = if i == 0 && j == 0 { 1.0 } else { 2.0 } / f64::from(width * height);
            waves.push(sum.map(|value| value * scale));
        }
    }
    let mut hash = String::new();
    base83((ACROSS - 1) + (DOWN - 1) * 9, 1, &mut hash);
    let most = waves[1..].iter().flatten().fold(0.0_f64, |most, value| most.max(value.abs()));
    let size = (most * 166.0 - 0.5).clamp(0.0, 82.0).floor() as u32;
    base83(size, 1, &mut hash);
    let [r, g, b] = waves[0].map(srgb);
    base83((r << 16) | (g << 8) | b, 4, &mut hash);
    for wave in &waves[1..] {
        let [r, g, b] = wave.map(|value| {
            let value = value / (f64::from(size + 1) / 166.0);
            (value.signum() * value.abs().sqrt() * 9.0 + 9.5).clamp(0.0, 18.0).floor() as u32
        });
        base83(r * 19 * 19 + g * 19 + b, 2, &mut hash);
    }
    hash
}

#[cfg(test)]
mod tests {
    use image::{Rgb, RgbImage};

    use super::*;

    fn made(format: ImageFormat, width: u32, height: u32) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(RgbImage::from_fn(width, height, |x, y| Rgb([x as u8, y as u8, 90]))).write_to(&mut out, format).expect("it encodes");
        out.into_inner()
    }

    fn has(file: &[u8], what: &str) -> bool {
        file.windows(what.len()).any(|part| part == what.as_bytes())
    }

    /// EXIF that says a picture lies on its side, and where it was taken.
    fn exif() -> Vec<u8> {
        [b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0".as_slice(), b"SECRET-PLACE"].concat()
    }

    #[test]
    fn a_jpeg_keeps_which_way_up_and_loses_the_rest() {
        let plain = made(ImageFormat::Jpeg, 40, 20);
        let segment = |marker: u8, inside: &[u8]| [&[0xff, marker][..], &(inside.len() as u16 + 2).to_be_bytes(), inside].concat();
        let with = [&plain[..2], &segment(0xe1, &[b"Exif\0\0".as_slice(), &exif()].concat()), &segment(0xe1, b"http://ns.adobe.com/xap/1.0/\0SECRET-XMP"), &segment(0xfe, b"SECRET-COMMENT"), &plain[2..], b"SECRET-TAIL"].concat();
        let picture = prepare("image/jpeg", &with).expect("a picture");
        assert!(!has(&picture.bytes, "SECRET") && has(&picture.bytes, "Exif"));
        assert_eq!((picture.width, picture.height, picture.animated), (20, 40, false), "turned as the camera was");
        assert!(picture.blur.len() == 28 && picture.thumb.is_none());
        let again = prepare("image/jpeg", &picture.bytes).expect("still a picture");
        assert_eq!((again.width, again.height), (20, 40));
    }

    #[test]
    fn a_small_one_fits_into_a_message() {
        // Like a photo: every dot is another one.
        let noise = image::RgbImage::from_fn(900, 900, |x, y| image::Rgb([(x * 7 + y * 13) as u8 ^ (x * y) as u8, (x * x + y) as u8, (y * 31) as u8]));
        let mut photo = Cursor::new(Vec::new());
        noise.write_to(&mut photo, ImageFormat::Png).expect("it can be written");
        for most in [purrlor_protocol::MAX_CARRIED, 18 * 1024] {
            let (address, width, height) = inline("image/png", photo.get_ref(), most).expect("there is a size that fits");
            assert!(address.len() <= most && purrlor_protocol::is_carried(&address), "{} {width} {height}", address.len());
        }
        assert!(inline("image/png", photo.get_ref(), 100).is_none());
    }

    #[test]
    fn a_png_loses_its_notes() {
        let plain = made(ImageFormat::Png, 30, 30);
        let chunk = |name: &[u8], inside: &[u8]| {
            let body = [name, inside].concat();
            [&(inside.len() as u32).to_be_bytes()[..], &body, &crc(&body).to_be_bytes()].concat()
        };
        let with = [&plain[..33], &chunk(b"tEXt", b"Comment\0SECRET"), &chunk(b"eXIf", &exif()), &plain[33..], b"SECRET"].concat();
        let picture = prepare("image/png", &with).expect("a picture");
        assert!(!has(&picture.bytes, "SECRET") && has(&picture.bytes, "eXIf"));
        assert!(prepare("image/png", &picture.bytes).is_some());
    }

    /// It is work in proportion to its size, however it is made: this one took minutes once.
    #[test]
    fn a_crafted_png_ends_soon() {
        let chunk = |name: &[u8], inside: &[u8]| [&(inside.len() as u32).to_be_bytes()[..], name, inside, &[0; 4]].concat();
        let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
        file.extend(chunk(b"iCCP", &vec![0; 8_000_000]));
        file.extend(chunk(b"IDAT", b"").repeat(200_000));
        file.extend(chunk(b"IEND", b""));
        let began = std::time::Instant::now();
        let (out, _) = clean_png(&file, Orientation::Rotate90).expect("every part is whole");
        assert_eq!(out.windows(4).filter(|part| *part == b"eXIf").count(), 1);
        assert!(began.elapsed().as_secs() < 10);
    }

    #[test]
    fn a_gif_stays_animated_and_loses_its_comments() {
        let mut out = Vec::new();
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut out);
        for shade in [0, 120, 240] {
            encoder.encode_frame(image::Frame::new(image::RgbaImage::from_pixel(900, 10, image::Rgba([shade, 0, 0, 255])))).expect("a frame");
        }
        drop(encoder);
        out.pop();
        out.extend(b"\x21\xfe\x06SECRET\x00\x21\xff\x0bXMP DataXMP\x06SECRET\x00\x3bSECRET");
        let picture = prepare("image/gif", &out).expect("a picture");
        assert!(!has(&picture.bytes, "SECRET"));
        assert!(picture.animated && picture.thumb.is_none(), "a small copy would be still");
    }

    #[test]
    fn a_webp_loses_its_notes() {
        let plain = made(ImageFormat::WebP, 16, 8);
        let mut with = b"RIFF\0\0\0\0WEBP".to_vec();
        put(&mut with, b"VP8X", &[0b1100, 0, 0, 0, 15, 0, 0, 7, 0, 0]);
        with.extend(&plain[12..]);
        put(&mut with, b"EXIF", &exif());
        put(&mut with, b"XMP ", b"SECRET");
        let length = (with.len() - 8) as u32;
        with[4..8].copy_from_slice(&length.to_le_bytes());
        let picture = prepare("image/webp", &with).expect("a picture");
        assert!(!has(&picture.bytes, "SECRET") && has(&picture.bytes, "EXIF"));
        assert_eq!((picture.width, picture.height), (8, 16));
    }

    #[test]
    fn too_much_and_broken_are_refused() {
        // A header that claims 100 000 by 100 000.
        let mut bomb = made(ImageFormat::Png, 1, 1);
        bomb[16..20].copy_from_slice(&100_000_u32.to_be_bytes());
        bomb[20..24].copy_from_slice(&100_000_u32.to_be_bytes());
        let sum = crc(&bomb[12..29]);
        bomb[29..33].copy_from_slice(&sum.to_be_bytes());
        assert!(prepare("image/png", &bomb).is_none());
        let mut gif = b"GIF89a\xff\xff\xff\xff\0\0\0".to_vec();
        gif.extend(b"\x2c\0\0\0\0\xff\xff\xff\xff\0\x02\x01\0\0\x3b");
        assert!(prepare("image/gif", &gif).is_none());
        for kind in ["image/png", "image/jpeg", "image/gif", "image/webp"] {
            assert!(prepare(kind, b"\x89PNG\r\n\x1a\n").is_none(), "{kind}");
        }
        // Cut anywhere, a file is refused and nothing falls over.
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Gif, ImageFormat::WebP] {
            let whole = made(format, 9, 9);
            for length in 0..whole.len() {
                prepare(format.to_mime_type(), &whole[..length]);
            }
        }
    }

    #[test]
    fn types_come_from_the_content() {
        assert_eq!(sniff(b"<svg xmlns=..."), Some("application/octet-stream"));
        assert_eq!(sniff(b"<!DOCTYPE html>"), Some("application/octet-stream"));
        assert_eq!(sniff(b"\0\0\0\x18ftypheic"), None);
        assert_eq!(sniff(b"\0\0\0\x18ftypisom"), Some("video/mp4"));
        assert_eq!(sniff(b"\xff\xf1\x50\x80"), Some("audio/aac"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WAVEfmt "), Some("audio/wav"));
    }
}
