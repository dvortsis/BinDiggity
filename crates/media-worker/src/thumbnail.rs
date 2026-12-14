use fast_image_resize::{
    PixelType, Resizer,
    images::{Image, ImageRef},
};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage};
use std::io::{self, Cursor};

pub const MAX_INPUT: usize = 16 * 1024 * 1024;
const MAX_SIDE: u32 = 16_384;
const MAX_PIXELS: u64 = 32 * 1024 * 1024;
const MAX_THUMB: u32 = 512;

pub fn thumbnail(bytes: &[u8], edge: u32) -> io::Result<Vec<u8>> {
    let invalid = |msg| io::Error::new(io::ErrorKind::InvalidData, msg);
    if bytes.len() > MAX_INPUT || !(1..=MAX_THUMB).contains(&edge) {
        return Err(invalid("input limit exceeded"));
    }
    let format = image::guess_format(bytes).map_err(io::Error::other)?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP
    ) {
        return Err(invalid("unsupported image"));
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(160 * 1024 * 1024);
    reader.limits(limits);
    // Check dimensions from the header before constructing the full decoder (WebP in particular).
    let (w, h) = ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(io::Error::other)?;
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || u64::from(w) * u64::from(h) > MAX_PIXELS
    {
        return Err(invalid("decoded dimensions exceed limit"));
    }
    let decoder = reader.into_decoder().map_err(io::Error::other)?;
    if decoder.total_bytes() > 160 * 1024 * 1024 {
        return Err(invalid("decoded allocation exceeds limit"));
    }
    let rgba = DynamicImage::from_decoder(decoder)
        .map_err(io::Error::other)?
        .into_rgba8();
    let longest = w.max(h);
    let scale = edge.min(longest);
    let width = (w * scale / longest).max(1);
    let height = (h * scale / longest).max(1);
    let src = ImageRef::new(w, h, rgba.as_raw(), PixelType::U8x4).map_err(io::Error::other)?;
    let mut dst = Image::new(width, height, PixelType::U8x4);
    Resizer::new()
        .resize(&src, &mut dst, None)
        .map_err(io::Error::other)?;
    let resized = RgbaImage::from_raw(width, height, dst.into_vec())
        .ok_or_else(|| invalid("invalid resize output"))?;
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(resized)
        .write_to(&mut out, ImageFormat::Png)
        .map_err(io::Error::other)?;
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;
    #[test]
    fn thumbnails_preserve_aspect_and_reject_invalid_images() {
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP] {
            let mut encoded = Cursor::new(Vec::new());
            DynamicImage::new_rgb8(40, 20)
                .write_to(&mut encoded, format)
                .unwrap();
            let png = thumbnail(encoded.get_ref(), 10).unwrap();
            assert_eq!(
                image::load_from_memory_with_format(&png, ImageFormat::Png)
                    .unwrap()
                    .dimensions(),
                (10, 5)
            );
        }
        let mut large = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(MAX_SIDE + 1, 1)
            .write_to(&mut large, ImageFormat::Png)
            .unwrap();
        assert!(thumbnail(large.get_ref(), MAX_THUMB).is_err());
        assert!(thumbnail(b"invalid", 12).is_err());
        assert!(thumbnail(&vec![0; MAX_INPUT + 1], 12).is_err());
    }
}
