//! Pictures of the roles and the owner (console-api.md, Amendment 2026-12-05 (6)): kept on disk
//! under their content hash between launches, decoded for drawing, and the owner's own fitted to
//! `yardd`'s limits before it is sent, as the console fits it (t-367). `yardd` still checks every
//! picture: fitting only saves the owner a refusal.
//!
//! They are kept in `pictures/` beside the settings, and fitted as the console fits them: 1024
//! pixels a side, 512 KB.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageReader, RgbImage};

use crate::client::{Fetch, ReadError, picture};

/// The longest side `yardd` takes, in pixels.
pub(crate) const MAX_SIDE: u32 = 1024;
/// The shortest side it takes.
pub(crate) const MIN_SIDE: u32 = 64;
/// The most bytes it takes.
pub(crate) const MAX_BYTES: usize = 512 * 1024;
/// The JPEG qualities tried in turn until a picture fits.
const QUALITIES: [u8; 5] = [85, 75, 65, 55, 50];
/// The longest side a picture is decoded to for drawing: a mark is drawn at most 48 points, at
/// up to 3 pixels a point.
pub(crate) const DRAWN_SIDE: u32 = 144;

const LIMITS: &str = "A picture must be 64 to 1024 pixels a side";
pub(crate) const UNREADABLE: &str = "This picture's format can't be read here; try a JPEG or PNG.";
const UNMADE: &str = "Not sent: this picture couldn't be made smaller; try a JPEG or PNG under 512 KB and 1024 pixels a side.";
const STILL_OVER: &str =
    "Not sent: this picture is still over 512 KB once made smaller; try a smaller one.";

/// Where pictures are kept: a folder beside the settings file. `None` when the settings are
/// kept nowhere, as in a test or a `--snap` run: pictures are then fetched each launch.
pub(crate) fn dir(settings: Option<&Path>) -> Option<PathBuf> {
    Some(settings?.parent()?.join("pictures"))
}

/// The content hash `yardd` gives `bytes`: their SHA-256, in lower-case hex.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The bytes of the picture of `name` at `hash`, its close-up's with `small`: those kept in `dir` when there are some, else
/// the console's, which are then kept. Bytes whose hash is not `hash` are the console's answer
/// for another picture (it changed after the nav was read, and the answer is not cached): they
/// are neither kept nor drawn, and the next read of the nav names the new hash.
pub(crate) fn load(
    fetch: &dyn Fetch,
    origin: &str,
    dir: Option<&Path>,
    name: &str,
    hash: &str,
    small: bool,
) -> Result<Vec<u8>, ReadError> {
    // The hash names a file: anything but hex is not one of yardd's.
    if !picture::is_hash(hash) {
        return Err(ReadError::NotYard);
    }
    if let Some(bytes) = dir
        .and_then(|d| std::fs::read(d.join(hash)).ok())
        .filter(|b| !b.is_empty())
    {
        return Ok(bytes);
    }
    let bytes = picture::get(fetch, origin, name, hash, small)?;
    if !sha256_hex(&bytes).eq_ignore_ascii_case(hash) {
        return Err(ReadError::NotYard);
    }
    if let Some(d) = dir {
        keep(d, hash, &bytes);
    }
    Ok(bytes)
}

/// Keeps `bytes` under `hash` in `dir`, whole or not at all. A picture that cannot be kept is
/// still drawn, and fetched again at the next launch.
pub(crate) fn keep(dir: &Path, hash: &str, bytes: &[u8]) {
    if !picture::is_hash(hash) {
        return;
    }
    let part = dir.join(format!(".{hash}.part"));
    let kept = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&part, bytes))
        .and_then(|()| std::fs::rename(&part, dir.join(hash)));
    if let Err(e) = kept {
        eprintln!("yard: could not keep a picture: {e}");
        let _ = std::fs::remove_file(&part);
    }
}

/// `bytes` decoded the right way up, by the orientation the file records.
fn decode(bytes: &[u8]) -> Option<DynamicImage> {
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Some(img)
}

/// The picture as RGBA for drawing, at most [`DRAWN_SIDE`] on its longer side: its width,
/// height and pixels. `None` when it cannot be read, and the mark stays.
pub(crate) fn drawn(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    rgba(bytes, DRAWN_SIDE)
}

/// The picture as RGBA, at most `side` on its longer side: its width, height and pixels.
pub(crate) fn rgba(bytes: &[u8], side: u32) -> Option<(u32, u32, Vec<u8>)> {
    let img = decode(bytes)?;
    let img = if img.width().max(img.height()) > side {
        img.thumbnail(side, side)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    Some((rgba.width(), rgba.height(), rgba.into_raw()))
}

/// Whether `bytes` begin as a PNG, a JPEG or a WebP: the types `yardd` takes, read as it reads
/// them.
fn taken(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xff, 0xd8, 0xff])
        || (bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
}

/// A picture with no transparency, on white: JPEG has no alpha, and black under a clear part
/// would show.
fn on_white(img: &DynamicImage) -> RgbImage {
    let rgba = img.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let over = |c: u8| ((c as u32 * a as u32 + 255 * (255 - a as u32)) / 255) as u8;
        image::Rgb([over(r), over(g), over(b)])
    })
}

/// `bytes` fitted to `yardd`'s limits: unchanged when already within every one; else at most
/// [`MAX_SIDE`] on the longest side, keeping its proportions and the right way up, as a JPEG at
/// falling quality until it is at most [`MAX_BYTES`]. A picture under [`MIN_SIDE`] a side, as it
/// is or once made smaller, is refused. The error is the line the owner reads.
pub(crate) fn fit(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    let img = decode(&bytes).ok_or_else(|| UNREADABLE.to_owned())?;
    let (w, h) = (img.width(), img.height());
    if w.min(h) < MIN_SIDE {
        return Err(format!("Not sent: {LIMITS}; this one is {w}×{h}."));
    }
    let long = w.max(h);
    if long <= MAX_SIDE && bytes.len() <= MAX_BYTES && taken(&bytes) {
        return Ok(bytes);
    }
    let k = (MAX_SIDE as f64 / long as f64).min(1.0);
    let (cw, ch) = ((w as f64 * k).round() as u32, (h as f64 * k).round() as u32);
    if cw.min(ch) < MIN_SIDE {
        return Err(format!(
            "Not sent: {LIMITS}; this one would be {cw}×{ch} once made smaller."
        ));
    }
    let sized = if (cw, ch) == (w, h) {
        img
    } else {
        img.resize_exact(cw, ch, FilterType::CatmullRom)
    };
    let rgb = on_white(&sized);
    for q in QUALITIES {
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, q)
            .encode_image(&rgb)
            .map_err(|_| UNMADE.to_owned())?;
        if out.len() <= MAX_BYTES {
            return Ok(out);
        }
    }
    Err(STILL_OVER.to_owned())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::fixtures::Fake;
    use image::{ImageFormat, RgbaImage};

    const ORIGIN: &str = "https://yard.example.ts.net";

    /// A picture `w` by `h` with a gradient, or noise, which no encoder makes small.
    pub(crate) fn picture(w: u32, h: u32, noise: bool, format: ImageFormat) -> Vec<u8> {
        let mut seed = 7u32;
        let img = RgbaImage::from_fn(w, h, |x, y| {
            if noise {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                // A gradient with grain: heavy as a PNG, light enough as a JPEG.
                let [a, b, c, _] = seed.to_le_bytes();
                let grain = |v: u32, n: u8| (v % 224) as u8 + n % 32;
                image::Rgba([grain(x, a), grain(y, b), grain(x + y, c), 255])
            } else {
                image::Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255])
            }
        });
        let mut out = Cursor::new(Vec::new());
        let img = DynamicImage::ImageRgba8(img);
        let img = if format == ImageFormat::Jpeg {
            DynamicImage::ImageRgb8(img.to_rgb8())
        } else {
            img
        };
        img.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        picture(w, h, false, ImageFormat::Png)
    }

    fn size(bytes: &[u8]) -> (u32, u32) {
        let img = image::load_from_memory(bytes).unwrap();
        (img.width(), img.height())
    }

    /// A JPEG that records orientation 6: shown turned a quarter clockwise, so its stored
    /// width is its shown height.
    fn turned_jpeg(w: u32, h: u32) -> Vec<u8> {
        let jpeg = picture(w, h, false, ImageFormat::Jpeg);
        let mut tiff = b"MM\0\x2a\0\0\0\x08".to_vec();
        tiff.extend([0, 1]); // one entry
        tiff.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0]); // Orientation, SHORT, 6
        tiff.extend([0, 0, 0, 0]); // no next directory
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend(tiff);
        let len = (app1.len() + 2) as u16;
        let mut out = jpeg[..2].to_vec();
        out.extend([0xff, 0xe1]);
        out.extend(len.to_be_bytes());
        out.extend(app1);
        out.extend(&jpeg[2..]);
        out
    }

    #[test]
    fn a_picture_within_every_limit_is_sent_unchanged() {
        for bytes in [
            png(200, 120),
            picture(1024, 64, false, ImageFormat::Jpeg),
            picture(300, 300, false, ImageFormat::WebP),
        ] {
            assert_eq!(fit(bytes.clone()).unwrap(), bytes);
        }
    }

    #[test]
    fn a_large_picture_is_made_1024_on_its_longest_side_as_a_jpeg() {
        let fitted = fit(png(2048, 1536)).unwrap();
        assert!(fitted.starts_with(&[0xff, 0xd8, 0xff]), "a JPEG");
        assert_eq!(size(&fitted), (1024, 768), "proportions kept");
        assert!(fitted.len() <= MAX_BYTES);
        let tall = fit(png(600, 3000)).unwrap();
        assert_eq!(size(&tall), (205, 1024));
    }

    #[test]
    fn a_picture_over_512_kb_is_encoded_again_at_falling_quality() {
        let heavy = picture(1000, 1000, true, ImageFormat::Png);
        assert!(heavy.len() > MAX_BYTES);
        let fitted = fit(heavy).unwrap();
        assert!(fitted.len() <= MAX_BYTES, "{}", fitted.len());
        assert_eq!(
            size(&fitted),
            (1000, 1000),
            "its size was already within limits"
        );
    }

    #[test]
    fn a_turned_photo_is_fitted_the_right_way_up() {
        // Stored 2000 wide and 1000 high, shown 1000 wide and 2000 high.
        let fitted = fit(turned_jpeg(2000, 1000)).unwrap();
        assert_eq!(size(&fitted), (512, 1024));
    }

    #[test]
    fn a_picture_under_64_pixels_a_side_is_refused() {
        assert_eq!(
            fit(png(50, 300)).unwrap_err(),
            "Not sent: A picture must be 64 to 1024 pixels a side; this one is 50×300."
        );
        assert_eq!(
            fit(png(4000, 200)).unwrap_err(),
            "Not sent: A picture must be 64 to 1024 pixels a side; this one would be 1024×51 once made smaller."
        );
    }

    #[test]
    fn a_file_that_is_no_picture_is_refused() {
        assert_eq!(fit(b"<svg></svg>".to_vec()).unwrap_err(), UNREADABLE);
        assert!(drawn(b"nothing").is_none());
    }

    #[test]
    fn a_picture_is_drawn_from_at_most_144_pixels_a_side() {
        let (w, h, rgba) = drawn(&png(600, 300)).unwrap();
        assert_eq!((w, h), (144, 72));
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        assert_eq!(drawn(&png(100, 100)).unwrap().0, 100);
    }

    fn scratch(tag: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("yard-app-pictures-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn a_picture_fetched_once_is_kept_by_its_hash() {
        let dir = scratch("kept");
        let fake = Fake::console();
        let ab = sha256_hex(b"first");
        fake.picture("surveyor", &ab, b"first");
        assert_eq!(
            load(&fake, ORIGIN, Some(&dir), "surveyor", &ab, false).unwrap(),
            b"first"
        );
        assert_eq!(std::fs::read(dir.join(&ab)).unwrap(), b"first");
        // Another launch with a console that does not answer still has it.
        let silent = Fake::silent();
        assert_eq!(
            load(&silent, ORIGIN, Some(&dir), "surveyor", &ab, false).unwrap(),
            b"first"
        );
        assert!(silent.asked().is_empty());
        // A new hash is a new picture, fetched.
        let cd = sha256_hex(b"second");
        fake.picture("surveyor", &cd, b"second");
        assert_eq!(
            load(&fake, ORIGIN, Some(&dir), "surveyor", &cd, false).unwrap(),
            b"second"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bytes_that_are_not_the_hash_asked_for_are_neither_kept_nor_drawn() {
        let dir = scratch("changed");
        let fake = Fake::console();
        // The picture changed after the nav was read: the console answers the old `?v=` with
        // the new bytes.
        let old = sha256_hex(b"old");
        fake.picture("surveyor", &old, b"new");
        assert_eq!(
            load(&fake, ORIGIN, Some(&dir), "surveyor", &old, false),
            Err(ReadError::NotYard)
        );
        assert!(!dir.exists(), "nothing is kept under the old hash");
    }

    #[test]
    fn a_hash_that_is_not_hex_names_no_file() {
        let dir = scratch("hex");
        let fake = Fake::console();
        fake.picture("surveyor", "../x", b"bytes");
        assert_eq!(
            load(&fake, ORIGIN, Some(&dir), "surveyor", "../x", false),
            Err(ReadError::NotYard)
        );
        assert!(fake.asked().is_empty());
        keep(&dir, "../x", b"bytes");
        assert!(!dir.exists());
    }

    #[test]
    fn with_nowhere_to_keep_a_picture_is_fetched() {
        let fake = Fake::console();
        let ef = sha256_hex(b"mine");
        fake.picture("owner", &ef, b"mine");
        assert_eq!(
            load(&fake, ORIGIN, None, "owner", &ef, false).unwrap(),
            b"mine"
        );
        assert_eq!(dir(None), None);
        assert_eq!(
            dir(Some(Path::new("/a/dev.yard.app/prefs.json"))),
            Some(PathBuf::from("/a/dev.yard.app/pictures"))
        );
    }
}
