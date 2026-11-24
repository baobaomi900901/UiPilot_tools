//! Signed history accepts single-image, chunky, unsigned 8-bit RGB and RGBA TIFF.
use crate::macos_launcher_image::{ImportError as E, INPUT};
use image::{
    metadata::{Cicp, Orientation},
    DynamicImage, RgbImage, RgbaImage,
};
use std::{collections::BTreeSet, io::Cursor};
use tiff::{
    decoder::{Decoder, DecodingResult, Limits},
    tags::Tag,
    ColorType,
};

// Decoder::new visits the first IFD before with_limits is available. Bound its tag
// table and every referenced value first, including strip-offset and byte-count arrays.
fn bounded_directory(data: &[u8]) -> Result<Option<&[u8]>, E> {
    if data.len() > INPUT {
        return Err(E::TooLarge);
    }
    let little = match data.get(..4) {
        Some(b"II\x2a\0") => true,
        Some(b"MM\0\x2a") => false,
        _ => return Err(E::Unsupported),
    };
    let short = |p: usize| -> Result<u16, E> {
        let bytes = data
            .get(p..p.checked_add(2).ok_or(E::Invalid)?)
            .ok_or(E::Invalid)?
            .try_into()
            .map_err(|_| E::Invalid)?;
        Ok(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let long = |p: usize| -> Result<usize, E> {
        let bytes = data
            .get(p..p.checked_add(4).ok_or(E::Invalid)?)
            .ok_or(E::Invalid)?
            .try_into()
            .map_err(|_| E::Invalid)?;
        Ok(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        } as usize)
    };
    let start = long(4)?;
    if start < 8 {
        return Err(E::Invalid);
    }
    let count = usize::from(short(start)?);
    if count > 128 {
        return Err(E::TooLarge);
    }
    let end = start.checked_add(2 + 12 * count).ok_or(E::Invalid)?;
    if long(end)? != 0 {
        return Err(E::Unsupported);
    }
    let mut seen = BTreeSet::new();
    let mut total = 0;
    let mut embedded_profile = None;
    for index in 0..count {
        let p = start + 2 + 12 * index;
        let tag = short(p)?;
        if !seen.insert(tag) {
            return Err(E::Invalid);
        }
        // Reject subimages, palettes, alternate color transforms and tiled layouts.
        if matches!(tag, 255 | 291 | 301 | 318..=325 | 330 | 342 | 513 | 514 | 529..=532 | 34665 | 34853 | 40965)
        {
            return Err(E::Unsupported);
        }
        let size = match short(p + 2)? {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 => 4,
            5 | 10 | 12 => 8,
            _ => return Err(E::Unsupported),
        };
        let length = long(p + 4)?.checked_mul(size).ok_or(E::TooLarge)?;
        if length > 64 * 1024 {
            return Err(E::TooLarge);
        }
        total += length;
        if total > 256 * 1024 {
            return Err(E::TooLarge);
        }
        if length > 4 {
            let offset = long(p + 8)?;
            let value = data
                .get(offset..offset.checked_add(length).ok_or(E::Invalid)?)
                .ok_or(E::Invalid)?;
            if tag == 34675 {
                // TIFF ICC Profile is an UNDEFINED byte array. Only the system's
                // known bytes may select a transform. No embedded profile is parsed.
                if short(p + 2)? != 7 || length < 128 {
                    return Err(E::Unsupported);
                }
                embedded_profile = Some(value);
            }
        } else if tag == 34675 {
            return Err(E::Unsupported);
        }
    }
    Ok(embedded_profile)
}

fn system_color_space(embedded: &[u8]) -> Result<Cicp, E> {
    use objc2_app_kit::NSColorSpace;
    for (space, cicp) in [
        (NSColorSpace::sRGBColorSpace(), Cicp::SRGB),
        (NSColorSpace::displayP3ColorSpace(), Cicp::DISPLAY_P3),
    ] {
        if space
            .ICCProfileData()
            .is_some_and(|native| native.len() == embedded.len() && native.to_vec() == embedded)
        {
            return Ok(cicp);
        }
    }
    Err(E::Unsupported)
}

pub(super) fn decode(data: &[u8]) -> Result<RgbaImage, E> {
    let color_space = bounded_directory(data)?
        .map(system_color_space)
        .transpose()?
        .unwrap_or(Cicp::SRGB);
    let mut limits = Limits::default();
    limits.decoding_buffer_size = 64 * 1024 * 1024;
    limits.intermediate_buffer_size = 16 * 1024 * 1024;
    limits.ifd_value_size = 64 * 1024;
    let mut decoder = Decoder::new(Cursor::new(data))
        .map_err(|_| E::Invalid)?
        .with_limits(limits);
    if decoder.more_images() {
        return Err(E::Unsupported);
    }
    let (width, height) = decoder.dimensions().map_err(|_| E::Invalid)?;
    if width == 0 || height == 0 {
        return Err(E::Invalid);
    }
    if width > 4096 || height > 4096 || u64::from(width) * u64::from(height) > 16_000_000 {
        return Err(E::TooLarge);
    }
    let mut tag = |key, default| {
        decoder
            .find_tag_unsigned::<u16>(key)
            .map(|found| found.unwrap_or(default))
            .map_err(|_| E::Invalid)
    };
    if tag(Tag::PhotometricInterpretation, 0)? != 2
        || tag(Tag::PlanarConfiguration, 1)? != 1
        || tag(Tag::NewSubfileType, 0)? != 0
        || !matches!(tag(Tag::Compression, 1)?, 1 | 5 | 8 | 32946 | 32773)
    {
        return Err(E::Unsupported);
    }
    let orientation = u8::try_from(tag(Tag::Orientation, 1)?)
        .ok()
        .and_then(Orientation::from_exif)
        .ok_or(E::Unsupported)?;
    let alpha = decoder
        .find_tag_unsigned_vec::<u16>(Tag::ExtraSamples)
        .map_err(|_| E::Invalid)?
        .unwrap_or_default();
    let color = decoder.colortype().map_err(|_| E::Unsupported)?;
    let channels = match (color, alpha.as_slice()) {
        (ColorType::RGB(8), []) => 3,
        (ColorType::RGBA(8), [1] | [2]) => 4,
        _ => return Err(E::Unsupported),
    };
    let bits = decoder
        .get_tag_u16_vec(Tag::BitsPerSample)
        .map_err(|_| E::Invalid)?;
    if bits != vec![8; channels] {
        return Err(E::Unsupported);
    }
    if decoder
        .find_tag_unsigned_vec::<u16>(Tag::SampleFormat)
        .map_err(|_| E::Invalid)?
        .is_some_and(|format| format.len() != channels || format.iter().any(|v| *v != 1))
    {
        return Err(E::Unsupported);
    }
    let DecodingResult::U8(mut pixels) = decoder.read_image().map_err(|_| E::Invalid)? else {
        return Err(E::Unsupported);
    };
    if pixels.len() != width as usize * height as usize * channels {
        return Err(E::Invalid);
    }
    let mut image = if channels == 3 {
        DynamicImage::ImageRgb8(RgbImage::from_raw(width, height, pixels).ok_or(E::Invalid)?)
    } else {
        if alpha == [1] {
            for pixel in pixels.chunks_exact_mut(4) {
                let a = u32::from(pixel[3]);
                for channel in &mut pixel[..3] {
                    if u32::from(*channel) > a {
                        return Err(E::Invalid);
                    }
                    if a != 0 {
                        *channel = ((u32::from(*channel) * 255 + a / 2) / a) as u8;
                    }
                }
            }
        }
        DynamicImage::ImageRgba8(RgbaImage::from_raw(width, height, pixels).ok_or(E::Invalid)?)
    };
    image.apply_orientation(orientation);
    let mut rgba = image.into_rgba8();
    if color_space == Cicp::DISPLAY_P3 {
        // ImageBuffer converts in place with bounded scratch, after alpha recovery.
        rgba.set_color_space(Cicp::DISPLAY_P3)
            .map_err(|_| E::Unsupported)?;
        rgba.apply_color_space(Cicp::SRGB, Default::default())
            .map_err(|_| E::Unsupported)?;
    }
    Ok(rgba)
}

#[cfg(test)]
pub(crate) fn appkit_icc_fixture(p3: bool, unknown: bool) -> Vec<u8> {
    let source: &[u8] = if p3 {
        include_bytes!("../../../tests/fixtures/macos-history-tiff/appkit-display-p3.tiff")
    } else {
        include_bytes!("../../../tests/fixtures/macos-history-tiff/appkit-p3-to-srgb.tiff")
    };
    with_system_profile(source, p3, unknown)
}

#[cfg(test)]
fn with_system_profile(source: &[u8], p3: bool, unknown: bool) -> Vec<u8> {
    use objc2_app_kit::NSColorSpace;
    let space = if p3 {
        NSColorSpace::displayP3ColorSpace()
    } else {
        NSColorSpace::sRGBColorSpace()
    };
    let mut profile = space
        .ICCProfileData()
        .expect("built-in system profile")
        .to_vec();
    if unknown {
        *profile.last_mut().unwrap() ^= 1;
    }
    // Preserve all native TIFF tags/pixels and replace the terminal ICC byte array
    // with the current machine's standard profile so OS profile changes are covered.
    let mut data = source.to_vec();
    assert_eq!(&data[..2], b"MM");
    let start = u32::from_be_bytes(data[4..8].try_into().unwrap()) as usize;
    let count = u16::from_be_bytes(data[start..start + 2].try_into().unwrap()) as usize;
    let tag = (0..count)
        .map(|n| start + 2 + 12 * n)
        .find(|&p| data[p..p + 2] == 34675u16.to_be_bytes())
        .unwrap();
    let offset = u32::from_be_bytes(data[tag + 8..tag + 12].try_into().unwrap()) as usize;
    let old = u32::from_be_bytes(data[tag + 4..tag + 8].try_into().unwrap()) as usize;
    assert_eq!(offset + old, data.len());
    data.truncate(offset);
    data[tag + 4..tag + 8].copy_from_slice(&(profile.len() as u32).to_be_bytes());
    data.extend_from_slice(&profile);
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiff::encoder::{colortype, TiffEncoder};
    const STRAIGHT: &[u8] =
        include_bytes!("../../../tests/fixtures/macos-history-tiff/appkit-sample.tiff");
    const ASSOCIATED: &[u8] =
        include_bytes!("../../../tests/fixtures/macos-history-tiff/appkit-associated-sample.tiff");

    #[test]
    fn tiff_system_icc_matches_full_profiles_and_converts_straight_channels() {
        let p3 = decode(&appkit_icc_fixture(true, false)).unwrap();
        let srgb = decode(&appkit_icc_fixture(false, false)).unwrap();
        assert_eq!(p3.dimensions(), (5, 3));
        for (converted, reference) in p3.pixels().zip(srgb.pixels()) {
            assert_eq!(converted.0, [27, 57, 99, 127]);
            assert_eq!(reference.0, [26, 56, 98, 127]);
            assert!(converted.0[..3]
                .iter()
                .zip(&reference.0[..3])
                .all(|(x, y)| x.abs_diff(*y) <= 1));
        }
        assert!(matches!(
            decode(&appkit_icc_fixture(true, true)),
            Err(E::Unsupported)
        ));
        assert!(matches!(
            decode(&appkit_icc_fixture(false, true)),
            Err(E::Unsupported)
        ));
    }

    #[test]
    fn tiff_system_icc_palette_tracks_native_srgb_with_exact_alpha() {
        let p3 =
            include_bytes!("../../../tests/fixtures/macos-history-tiff/appkit-p3-palette.tiff");
        let srgb =
            include_bytes!("../../../tests/fixtures/macos-history-tiff/appkit-srgb-palette.tiff");
        let converted = decode(&with_system_profile(p3, true, false)).unwrap();
        let reference = decode(&with_system_profile(srgb, false, false)).unwrap();
        assert_eq!(converted.dimensions(), (5, 3));
        assert_eq!(converted.dimensions(), reference.dimensions());
        for (actual, oracle) in converted.pixels().zip(reference.pixels()) {
            assert_eq!(actual[3], oracle[3]);
            for channel in 0..3 {
                assert!(actual[channel].abs_diff(oracle[channel]) <= 1);
            }
        }
    }

    fn tag_at(data: &[u8], target: u16) -> usize {
        assert_eq!(&data[..2], b"MM");
        let start = u32::from_be_bytes(data[4..8].try_into().unwrap()) as usize;
        let n = u16::from_be_bytes(data[start..start + 2].try_into().unwrap()) as usize;
        (0..n)
            .map(|i| start + 2 + 12 * i)
            .find(|&p| u16::from_be_bytes(data[p..p + 2].try_into().unwrap()) == target)
            .unwrap()
    }

    #[test]
    fn tiff_exact_pixels_orientation_and_alpha() {
        for (data, rgba) in [
            (STRAIGHT, [27, 58, 99, 127]),
            (ASSOCIATED, [26, 58, 98, 127]),
        ] {
            let image = decode(data).unwrap();
            assert_eq!(image.dimensions(), (5, 3));
            assert!(image.pixels().all(|p| p.0 == rgba));
        }
        let mut output = Cursor::new(Vec::new());
        {
            let mut encoder = TiffEncoder::new(&mut output).unwrap();
            let mut frame = encoder.new_image::<colortype::RGB8>(2, 1).unwrap();
            frame.encoder().write_tag(Tag::Orientation, 6u16).unwrap();
            frame.write_data(&[255, 0, 0, 0, 0, 255]).unwrap();
        }
        let rotated = decode(output.get_ref()).unwrap();
        assert_eq!(rotated.dimensions(), (1, 2));
        assert_eq!(rotated.as_raw(), &[255, 0, 0, 255, 0, 0, 255, 255]);
    }

    #[test]
    fn tiff_rejects_extra_pages_formats_invalid_alpha_and_excessive_allocations() {
        let mut output = Cursor::new(Vec::new());
        {
            let mut encoder = TiffEncoder::new(&mut output).unwrap();
            encoder
                .write_image::<colortype::RGB8>(1, 1, &[1, 2, 3])
                .unwrap();
            encoder
                .write_image::<colortype::RGB8>(1, 1, &[4, 5, 6])
                .unwrap();
        }
        assert!(matches!(decode(output.get_ref()), Err(E::Unsupported)));
        assert!(matches!(decode(&vec![0; INPUT + 1]), Err(E::TooLarge)));
        for (tag, value) in [(256, 4097u16), (274, 9), (338, 0), (284, 2), (262, 5)] {
            let mut altered = STRAIGHT.to_vec();
            let offset = tag_at(&altered, tag) + 8;
            altered[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
            assert!(decode(&altered).is_err());
        }
        let mut excessive = STRAIGHT.to_vec();
        let pos = tag_at(&excessive, 258) + 4;
        excessive[pos..pos + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(matches!(decode(&excessive), Err(E::TooLarge)));
        let mut invalid = ASSOCIATED.to_vec();
        let offset = tag_at(&invalid, 273) + 8;
        let strip = u32::from_be_bytes(invalid[offset..offset + 4].try_into().unwrap()) as usize;
        invalid[strip..strip + 4].copy_from_slice(&[1, 0, 0, 0]);
        assert!(matches!(decode(&invalid), Err(E::Invalid)));
        invalid[strip] = 0;
        assert_eq!(decode(&invalid).unwrap().get_pixel(0, 0).0, [0, 0, 0, 0]);
    }
}
