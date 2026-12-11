use super::{Display, LAYOUT, Pixels, Region, encode_png, pixel_region};
use crate::macos_capture::Rect;
use image::{ImageReader, Limits, RgbaImage, imageops};
use std::{collections::HashMap, io::Cursor, sync::Arc};

pub(super) fn region_on_display(display: &Display) -> Region {
    let b = display.bounds;
    Region {
        left: b.x,
        top: b.y,
        right: b.x + b.width,
        bottom: b.y + b.height,
    }
}

pub(super) fn intersection(a: Region, b: Region) -> Option<Region> {
    let rect = Region {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    (rect.left < rect.right && rect.top < rect.bottom).then_some(rect)
}

pub(super) fn translate(r: Region, x: f64, y: f64) -> Region {
    Region {
        left: r.left + x,
        top: r.top + y,
        right: r.right + x,
        bottom: r.bottom + y,
    }
}

fn desktop_bounds(displays: &[Display]) -> Option<Region> {
    let mut regions = displays.iter().map(region_on_display);
    let first = regions.next()?;
    Some(regions.fold(first, |a, b| Region {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }))
}

pub(super) fn global_region(
    displays: &[Display],
    anchor: &Display,
    region: Region,
) -> Option<Region> {
    if ![region.left, region.top, region.right, region.bottom]
        .iter()
        .all(|n| n.is_finite())
        || region.right - region.left < 1.
        || region.bottom - region.top < 1.
    {
        return None;
    }
    intersection(
        translate(region, anchor.bounds.x, anchor.bounds.y),
        desktop_bounds(displays)?,
    )
}

#[derive(Clone)]
pub(super) struct Span {
    pub(super) png: Arc<Vec<u8>>,
    pub(super) display: Display,
    pub(super) pixels: Pixels,
}

pub(super) fn compose(
    displays: &[Display],
    frames: &HashMap<u32, Arc<Vec<u8>>>,
    area: Region,
) -> Result<Span, String> {
    let parts: Vec<_> = displays
        .iter()
        .filter_map(|d| intersection(region_on_display(d), area).map(|r| (d, r)))
        .collect();
    if parts.len() < 2 {
        return Err("请拖过两个显示器的可见区域。".into());
    }
    let scale = parts
        .iter()
        .map(|(d, _)| {
            (d.pixel_width as f64 / d.bounds.width).max(d.pixel_height as f64 / d.bounds.height)
        })
        .fold(1., f64::max);
    let x = |v: f64| ((v - area.left) * scale).round() as u32;
    let y = |v: f64| ((v - area.top) * scale).round() as u32;
    let (width, height) = (x(area.right), y(area.bottom));
    if width == 0
        || height == 0
        || width > 16384
        || height > 16384
        || u64::from(width) * u64::from(height) > 64_000_000
    {
        return Err("跨屏区域过大，请缩小选区。".into());
    }
    let mut canvas = RgbaImage::new(width, height);
    for (d, r) in parts {
        let source = translate(r, -d.bounds.x, -d.bounds.y);
        let Some(crop) = pixel_region(d, source) else {
            continue;
        };
        let (left, top) = (x(r.left), y(r.top));
        let (w, h) = (x(r.right) - left, y(r.bottom) - top);
        if w == 0 || h == 0 {
            continue;
        }
        let frame = frames.get(&d.id).ok_or(LAYOUT)?;
        let mut reader =
            ImageReader::with_format(Cursor::new(frame.as_slice()), image::ImageFormat::Png);
        let mut limits = Limits::default();
        limits.max_image_width = Some(d.pixel_width as u32);
        limits.max_image_height = Some(d.pixel_height as u32);
        limits.max_alloc = Some(512 * 1024 * 1024);
        reader.limits(limits);
        let image = reader.decode().map_err(|_| "无法读取冻结画面。")?;
        if (image.width(), image.height()) != (d.pixel_width as u32, d.pixel_height as u32) {
            return Err(LAYOUT.into());
        }
        let patch = image
            .crop_imm(crop.x, crop.y, crop.width, crop.height)
            .into_rgba8();
        let patch = if patch.width() == w && patch.height() == h {
            patch
        } else {
            imageops::resize(&patch, w, h, imageops::FilterType::Triangle)
        };
        imageops::replace(&mut canvas, &patch, i64::from(left), i64::from(top));
    }
    Ok(Span {
        png: Arc::new(encode_png(&canvas)?),
        display: Display {
            id: 0,
            bounds: Rect {
                x: area.left,
                y: area.top,
                width: area.right - area.left,
                height: area.bottom - area.top,
            },
            pixel_width: width as usize,
            pixel_height: height as usize,
            rotation: 0.,
        },
        pixels: Pixels {
            x: 0,
            y: 0,
            width,
            height,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn joins_negative_origin_and_mixed_scale_displays() {
        let display = |id, x, pixels| Display {
            id,
            bounds: Rect {
                x,
                y: 0.,
                width: 10.,
                height: 8.,
            },
            pixel_width: pixels,
            pixel_height: pixels * 8 / 10,
            rotation: 0.,
        };
        let displays = [display(5, -10., 10), display(7, 0., 20)];
        let solid = |d: &Display, rgba| {
            Arc::new(
                encode_png(&RgbaImage::from_pixel(
                    d.pixel_width as u32,
                    d.pixel_height as u32,
                    Rgba(rgba),
                ))
                .unwrap(),
            )
        };
        let frames = HashMap::from([
            (5, solid(&displays[0], [255, 0, 0, 255])),
            (7, solid(&displays[1], [0, 255, 0, 255])),
        ]);
        let area = global_region(
            &displays,
            &displays[0],
            Region {
                left: 5.,
                top: 1.,
                right: 14.,
                bottom: 7.,
            },
        )
        .unwrap();
        let span = compose(&displays, &frames, area).unwrap();
        let image = image::load_from_memory(&span.png).unwrap().into_rgba8();
        assert_eq!(image.dimensions(), (18, 12));
        assert_eq!(*image.get_pixel(9, 11), Rgba([255, 0, 0, 255]));
        assert_eq!(*image.get_pixel(10, 11), Rgba([0, 255, 0, 255]));
    }
}
