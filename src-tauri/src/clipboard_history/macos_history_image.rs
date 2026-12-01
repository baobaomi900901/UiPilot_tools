//! Bounded normalization shared by the signed history collector and its private-board tests.
use super::{
    macos_observer::Content,
    model::MAX_IMAGE_PNG_BYTES,
    preview::{encode_rgba_png_to, image_fingerprint, prepare_thumbnail, PreparedImage},
};
use crate::macos_launcher_image::{decode_rgba, CappedOutput, ImportError};
use base64::{engine::general_purpose::STANDARD, Engine};
pub(super) const MAX_PNG: usize = 4 * 1024 * 1024;
// Host-private: intentionally has no Serialize, Debug or public plugin representation.
#[derive(Eq, PartialEq)]
pub(super) struct HistoryImage {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) fingerprint: String,
    pub(super) prepared: PreparedImage,
}

pub(super) fn candidate(bytes: &[u8]) -> Content {
    from_decoded(decode_rgba(bytes, image::ImageFormat::Png))
}

pub(super) fn from_decoded(result: Result<image::RgbaImage, ImportError>) -> Content {
    let rgba = match result {
        Ok(rgba) => rgba,
        Err(ImportError::TooLarge) => return Content::TooLarge,
        Err(ImportError::Unsupported) => return Content::Unsupported,
        Err(_) => return Content::Unavailable,
    };
    let (width, height) = rgba.dimensions();
    let mut output = CappedOutput::new(MAX_IMAGE_PNG_BYTES);
    let encoded = encode_rgba_png_to(&mut output, width, height, &rgba);
    let Ok(png) = output.finish() else {
        return Content::TooLarge;
    };
    if encoded.is_err() {
        return Content::Unavailable;
    }
    let Ok(prepared) = prepare_thumbnail(width, height, &rgba, png) else {
        return Content::Unavailable;
    };
    Content::Png(HistoryImage {
        width,
        height,
        fingerprint: image_fingerprint(width, height, &rgba),
        prepared,
    })
}

// 50 * (32 KiB base64 + bounded metadata) fits the existing 2 MiB WK reply.
const PANEL_PNG: usize = 24 * 1024;
pub(super) fn panel_thumbnail(
    image: &HistoryImage,
) -> Result<String, super::macos_store::StoreError> {
    let source = &image.prepared.thumbnail_data_url;
    let payload = source
        .strip_prefix("data:image/png;base64,")
        .ok_or(super::macos_store::StoreError::Corrupt)?;
    if payload.len() <= PANEL_PNG / 3 * 4 {
        return Ok(source.clone());
    }
    let bytes = STANDARD
        .decode(payload)
        .map_err(|_| super::macos_store::StoreError::Corrupt)?;
    let mut pixels = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .map_err(|_| super::macos_store::StoreError::Corrupt)?
        .into_rgba8();
    loop {
        pixels = image::imageops::resize(
            &pixels,
            pixels.width().div_ceil(2),
            pixels.height().div_ceil(2),
            image::imageops::FilterType::Nearest,
        );
        let mut bytes = Vec::new();
        encode_rgba_png_to(&mut bytes, pixels.width(), pixels.height(), &pixels)
            .map_err(|_| super::macos_store::StoreError::Corrupt)?;
        if bytes.len() <= PANEL_PNG {
            return Ok(format!("data:image/png;base64,{}", STANDARD.encode(bytes)));
        }
    }
}
