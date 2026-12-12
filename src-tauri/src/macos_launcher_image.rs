//! Image input for a future trusted launcher paste gesture. Never opens the general pasteboard.
use std::io::{self, Cursor, Write};

use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits};
use objc2_app_kit::NSPasteboard;
use objc2_foundation::NSString;

pub(crate) const INPUT: usize = 8 * 1024 * 1024;
pub(crate) const ORIGINAL: usize = 3 * 1024 * 1024;
const PREVIEW: usize = 40 * 1024;
const FORMATS: [(&str, ImageFormat); 3] = [
    ("public.png", ImageFormat::Png),
    ("public.jpeg", ImageFormat::Jpeg),
    ("com.microsoft.bmp", ImageFormat::Bmp),
];

#[derive(Debug, PartialEq)]
pub(crate) enum ImportError {
    Invalid,
    TooLarge,
    Unsupported,
    Changed,
}
pub(crate) struct Snapshot {
    pub width: u32,
    pub height: u32,
    pub original: Vec<u8>,
    pub preview: Vec<u8>,
}

pub(crate) struct CappedOutput {
    data: Vec<u8>,
    limit: usize,
    exceeded: bool,
}
impl CappedOutput {
    pub(crate) fn new(limit: usize) -> Self { Self { data: Vec::new(), limit, exceeded: false } }
    pub(crate) fn finish(self) -> Result<Vec<u8>, ImportError> {
        if self.exceeded { Err(ImportError::TooLarge) } else { Ok(self.data) }
    }
}
impl Write for CappedOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.data.len() {
            self.exceeded = true;
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.data.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn encode_png(pixels: &image::RgbaImage, limit: usize) -> Result<Vec<u8>, ImportError> {
    let mut output = CappedOutput::new(limit);
    let result = image::codecs::png::PngEncoder::new(&mut output).write_image(
        pixels.as_raw(),
        pixels.width(),
        pixels.height(),
        image::ExtendedColorType::Rgba8,
    );
    result.map_err(|_| {
        if output.exceeded {
            ImportError::TooLarge
        } else {
            ImportError::Invalid
        }
    })?;
    Ok(output.data)
}

// Walk JPEG segments so Exif thumbnails and comment text are treated as metadata.
// Entropy-coded scans allow stuffed FF bytes, restart markers and multiple SOS segments.
fn check_single_jpeg(bytes: &[u8]) -> Result<(), ImportError> {
    let mut input = bytes
        .strip_prefix(&[0xff, 0xd8])
        .ok_or(ImportError::Invalid)?;
    let mut scan = false;
    loop {
        if scan {
            let offset = input
                .iter()
                .position(|b| *b == 0xff)
                .ok_or(ImportError::Invalid)?;
            input = &input[offset..];
        }
        input = input.strip_prefix(&[0xff]).ok_or(ImportError::Invalid)?;
        while input.first() == Some(&0xff) {
            input = &input[1..];
        }
        let (&marker, rest) = input.split_first().ok_or(ImportError::Invalid)?;
        input = rest;
        match marker {
            0x00 | 0xd0..=0xd7 if scan => continue,
            0xd9 if input.is_empty() => return Ok(()),
            0xd8 | 0xd9 => return Err(ImportError::Unsupported),
            0x01 => continue,
            _ => {}
        }
        let header = input.get(..2).ok_or(ImportError::Invalid)?;
        let length = usize::from(u16::from_be_bytes([header[0], header[1]]));
        let payload = input.get(2..length).ok_or(ImportError::Invalid)?;
        if marker == 0xe2 && payload.starts_with(b"MPF\0") {
            return Err(ImportError::Unsupported);
        }
        input = &input[length..];
        scan = marker == 0xda;
    }
}

pub(crate) fn decode_rgba(bytes: &[u8], format: ImageFormat) -> Result<image::RgbaImage, ImportError> {
    if bytes.len() > INPUT {
        return Err(ImportError::TooLarge);
    }
    if image::guess_format(bytes).ok() != Some(format) {
        return Err(ImportError::Invalid);
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(128 * 1024 * 1024);
    if format == ImageFormat::Png {
        let header =
            image::codecs::png::PngDecoder::with_limits(Cursor::new(bytes), limits.clone())
                .map_err(|_| ImportError::Invalid)?;
        if header.is_apng().map_err(|_| ImportError::Invalid)? {
            return Err(ImportError::Unsupported);
        }
    }
    if format == ImageFormat::Jpeg {
        check_single_jpeg(bytes)?;
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| ImportError::Invalid)?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 16_000_000 {
        return Err(ImportError::TooLarge);
    }
    let orientation = decoder.orientation().map_err(|_| ImportError::Invalid)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(|_| ImportError::Invalid)?;
    image.apply_orientation(orientation);
    Ok(image.into_rgba8())
}

pub(super) fn normalize(bytes: &[u8], format: ImageFormat) -> Result<Snapshot, ImportError> {
    let rgba = decode_rgba(bytes, format)?;
    let (width, height) = rgba.dimensions();
    let original = encode_png(&rgba, ORIGINAL)?;
    let mut edge = 512.min(width.max(height));
    let preview = loop {
        let pw = (width * edge / width.max(height)).max(1);
        let ph = (height * edge / width.max(height)).max(1);
        let preview = image::imageops::resize(&rgba, pw, ph, image::imageops::FilterType::Nearest);
        match encode_png(&preview, PREVIEW) {
            Err(ImportError::TooLarge) if edge > 1 => edge = (edge / 2).max(1),
            result => break result?,
        }
    };
    Ok(Snapshot {
        width,
        height,
        original,
        preview,
    })
}

fn capture(
    count: impl Fn() -> isize,
    expected: isize,
    read: impl FnOnce() -> Result<(ImageFormat, Vec<u8>), ImportError>,
) -> Result<Snapshot, ImportError> {
    if count() != expected {
        return Err(ImportError::Changed);
    }
    let offer = read();
    if count() != expected {
        return Err(ImportError::Changed);
    }
    let (format, bytes) = offer?;
    normalize(&bytes, format)
}

pub(crate) fn read_paste(board: &NSPasteboard, expected: isize) -> Result<Snapshot, ImportError> {
    capture(
        || board.changeCount(),
        expected,
        || {
            let items = board.pasteboardItems().ok_or(ImportError::Invalid)?;
            if items.len() != 1 {
                return Err(ImportError::Unsupported);
            }
            let item = items.objectAtIndex(0);
            let types = item.types();
            if types.len() > 64 {
                return Err(ImportError::TooLarge);
            }
            for (name, format) in FORMATS {
                let name = NSString::from_str(name);
                if types.iter().any(|kind| kind == name) {
                    let data = item.dataForType(&name).ok_or(ImportError::Invalid)?;
                    if data.len() > INPUT {
                        return Err(ImportError::TooLarge);
                    }
                    return Ok((format, data.to_vec()));
                }
            }
            Err(ImportError::Unsupported)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_and_preview_are_distinct_pngs_for_all_native_types() {
        for (_, format) in FORMATS {
            let source = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
                1024,
                256,
                image::Rgb([1, 2, 3]),
            ));
            let mut encoded = Cursor::new(Vec::new());
            source.write_to(&mut encoded, format).unwrap();
            let snapshot = capture(|| 1, 1, || Ok((format, encoded.into_inner()))).unwrap();
            assert_eq!((snapshot.width, snapshot.height), (1024, 256));
            for (data, expected) in [
                (snapshot.original, (1024, 256)),
                (snapshot.preview, (512, 128)),
            ] {
                assert_eq!(image::guess_format(&data).unwrap(), ImageFormat::Png);
                let image = image::load_from_memory(&data).unwrap();
                assert_eq!((image.width(), image.height()), expected);
            }
        }
    }

    #[test]
    fn multi_image_and_oversized_inputs_are_rejected() {
        let mut apng = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut apng, 1, 1);
            encoder.set_animated(2, 0).unwrap();
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[1]).unwrap();
            writer.write_image_data(&[2]).unwrap();
        }
        assert!(matches!(
            normalize(&apng, ImageFormat::Png),
            Err(ImportError::Unsupported)
        ));
        let mut jpg = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(1, 1)
            .write_to(&mut jpg, ImageFormat::Jpeg)
            .unwrap();
        let mut jpg = jpg.into_inner();
        jpg.extend_from_within(..);
        assert!(matches!(
            normalize(&jpg, ImageFormat::Jpeg),
            Err(ImportError::Unsupported)
        ));
        assert!(matches!(
            normalize(&vec![0; INPUT + 1], ImageFormat::Bmp),
            Err(ImportError::TooLarge)
        ));
        let mut wide = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(4097, 1)
            .write_to(&mut wide, ImageFormat::Png)
            .unwrap();
        assert!(normalize(wide.get_ref(), ImageFormat::Png).is_err());
    }

    #[test]
    #[ignore = "requires macOS pasteboard service; uses only a unique private pasteboard"]
    fn private_native_pasteboard_preserves_alpha_and_applies_jpeg_orientation() {
        objc2::rc::autoreleasepool(|_| {
            let board = NSPasteboard::pasteboardWithUniqueName();
            let pixels = image::RgbaImage::from_fn(24, 12, |x, _| {
                if x < 12 {
                    image::Rgba([255, 0, 0, 0])
                } else {
                    image::Rgba([0, 0, 255, 255])
                }
            });
            for (name, format) in FORMATS.into_iter().take(2) {
                let mut encoded = Cursor::new(Vec::new());
                let source = DynamicImage::ImageRgba8(pixels.clone());
                if format == ImageFormat::Jpeg {
                    DynamicImage::ImageRgb8(source.to_rgb8())
                        .write_to(&mut encoded, format)
                        .unwrap();
                } else {
                    source.write_to(&mut encoded, format).unwrap();
                }
                let mut bytes = encoded.into_inner();
                if format == ImageFormat::Jpeg {
                    // A minimal little-endian Exif IFD with orientation 6 (90° clockwise).
                    let app1 = [
                        0xff, 0xe1, 0, 34, 69, 120, 105, 102, 0, 0, 73, 73, 42, 0, 8, 0, 0, 0, 1,
                        0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
                    ];
                    bytes.splice(2..2, app1);
                }
                board.clearContents();
                assert!(board.setData_forType(
                    Some(&objc2_foundation::NSData::with_bytes(&bytes)),
                    &NSString::from_str(name)
                ));
                let captured = read_paste(&board, board.changeCount()).unwrap();
                for png in [&captured.original, &captured.preview] {
                    let out = image::load_from_memory(png).unwrap().into_rgba8();
                    if format == ImageFormat::Jpeg {
                        assert_eq!(out.dimensions(), (12, 24));
                        assert!(out.get_pixel(4, 2)[0] > 200);
                        assert!(out.get_pixel(4, 22)[2] > 200);
                    } else {
                        assert_eq!(out, pixels);
                    }
                }
            }
            board.clearContents();
        });
    }

    #[test]
    fn changed_offers_never_decode_and_stale_requests_never_read() {
        let count = std::cell::Cell::new(7);
        assert!(matches!(
            capture(|| count.get(), 6, || unreachable!()),
            Err(ImportError::Changed)
        ));
        assert!(matches!(
            capture(
                || count.get(),
                7,
                || {
                    count.set(8);
                    Err(ImportError::Invalid)
                }
            ),
            Err(ImportError::Changed)
        ));
    }
}
